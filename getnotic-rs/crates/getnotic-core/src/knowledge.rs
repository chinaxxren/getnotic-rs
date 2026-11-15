//! Local embeddings for the same note/audio projection used by keyword search.

use crate::embeddings::{MEETING_SIMILARITY_FLOOR, MODEL_ID, dot, vector_bytes};
use crate::{KnowledgeHit, Library};
use anyhow::Result;
use rusqlite::params;

impl Library {
    pub fn knowledge_needing_embeddings(&self) -> Result<Vec<KnowledgeHit>> {
        self.with_db(|db| {
            let mut query = db.prepare(
                "SELECT source_type, source_id, title, content FROM knowledge_sources s
                 WHERE source_type IN ('note', 'audio') AND NOT EXISTS
                 (SELECT 1 FROM knowledge_embeddings e WHERE e.source_id = s.id AND e.model_id = ?1)
                 ORDER BY id",
            )?;
            let rows = query.query_map([MODEL_ID], |row| {
                Ok(KnowledgeHit {
                    source_type: row.get(0)?,
                    source_id: row.get(1)?,
                    title: row.get(2)?,
                    content: row.get(3)?,
                    snippet: String::new(),
                    rank: 0.0,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Discard late vectors if the source changed while the model was working.
    pub fn store_knowledge_embeddings(
        &self,
        source: &KnowledgeHit,
        texts: &[String],
        vectors: &[Vec<f32>],
    ) -> Result<()> {
        anyhow::ensure!(!self.is_read_only(), "the library is open read-only");
        anyhow::ensure!(texts.len() == vectors.len(), "embedding count mismatch");
        let id = format!("{}:{}", source.source_type, source.source_id);
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM knowledge_sources WHERE id = ?1 AND title = ?2 AND content = ?3)",
                params![id, source.title, source.content], |row| row.get(0),
            )?;
            if !current { return Ok(()); }
            tx.execute("DELETE FROM knowledge_embeddings WHERE source_id = ?1", [&id])?;
            {
                let mut insert = tx.prepare("INSERT INTO knowledge_embeddings(source_id, ordinal, model_id, text, vec) VALUES (?1, ?2, ?3, ?4, ?5)")?;
                for (ordinal, (text, vector)) in texts.iter().zip(vectors).enumerate() {
                    anyhow::ensure!(!vector.is_empty() && vector.iter().all(|v| v.is_finite()), "invalid embedding");
                    insert.execute(params![id, ordinal as i64, MODEL_ID, text, vector_bytes(vector)])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn semantic_knowledge(&self, vector: &[f32], limit: usize) -> Result<Vec<KnowledgeHit>> {
        if vector.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.with_db(|db| {
            let mut query = db.prepare(
                "SELECT s.source_type, s.source_id, s.title, e.text, e.vec FROM knowledge_embeddings e
                 JOIN knowledge_sources s ON s.id = e.source_id
                 WHERE e.model_id = ?1 AND s.source_type IN ('note', 'audio')",
            )?;
            let mut rows = query.query([MODEL_ID])?;
            let mut best = std::collections::HashMap::<(String, String), KnowledgeHit>::new();
            while let Some(row) = rows.next()? {
                let bytes: Vec<u8> = row.get(4)?;
                let Some(score) = dot(&bytes, vector) else { continue; };
                if !score.is_finite() || score <= MEETING_SIMILARITY_FLOOR { continue; }
                let key = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
                if best.get(&key).is_some_and(|hit| -hit.rank >= score as f64) { continue; }
                let text: String = row.get(3)?;
                best.insert(key.clone(), KnowledgeHit {
                    source_type: key.0, source_id: key.1, title: row.get(2)?,
                    snippet: text.clone(), content: text, rank: -(score as f64),
                });
            }
            let mut hits = best.into_values().collect::<Vec<_>>();
            hits.sort_by(|a,b| a.rank.total_cmp(&b.rank).then_with(|| a.source_id.cmp(&b.source_id)));
            hits.truncate(limit);
            Ok(hits)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LibraryPaths;

    fn source(id: &str, text: &str) -> (String, String, String, String) {
        ("note".into(), id.into(), id.into(), text.into())
    }

    #[test]
    fn single_source_mutations_and_audio_deletion_remove_derived_content() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        library
            .index_knowledge_source("note", "a", "A", "apple")
            .unwrap();
        let old = library.knowledge_needing_embeddings().unwrap().remove(0);
        library
            .store_knowledge_embeddings(&old, &["apple".into()], &[vec![1., 0.]])
            .unwrap();
        library
            .index_knowledge_source("note", "a", "A", "banana")
            .unwrap();
        assert_eq!(library.knowledge_needing_embeddings().unwrap().len(), 1);
        assert!(library.semantic_knowledge(&[1., 0.], 1).unwrap().is_empty());
        let new = library.knowledge_needing_embeddings().unwrap().remove(0);
        library
            .store_knowledge_embeddings(&new, &["banana".into()], &[vec![0., 1.]])
            .unwrap();
        library.remove_knowledge_source("note", "a").unwrap();
        library
            .store_knowledge_embeddings(&new, &["banana".into()], &[vec![0., 1.]])
            .unwrap();
        let meeting = library
            .create_meeting("Call", "test", chrono::Utc::now())
            .unwrap();
        let id = meeting.id.to_string();
        library
            .index_knowledge_source("audio", &id, "Call", "budget")
            .unwrap();
        let audio = library.knowledge_needing_embeddings().unwrap().remove(0);
        library
            .store_knowledge_embeddings(&audio, &["budget".into()], &[vec![1., 0.]])
            .unwrap();
        library.tombstone_meetings(&[meeting]).unwrap();
        assert!(library.search_knowledge("budget", 1).unwrap().is_empty());
        library
            .with_db(|db| {
                let count: i64 =
                    db.query_row("SELECT count(*) FROM knowledge_embeddings", [], |row| {
                        row.get(0)
                    })?;
                assert_eq!(count, 0);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn rebuild_failure_rolls_back_text_graph_and_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let sources = [source("a", "old apple"), source("b", "old banana")];
        let edges = [("note:a".into(), "note:b".into())];
        library.replace_knowledge_index(&sources, &edges).unwrap();
        let hit = library.search_knowledge("apple", 1).unwrap().remove(0);
        library
            .store_knowledge_embeddings(&hit, &["old apple".into()], &[vec![1., 0.]])
            .unwrap();
        library.with_db(|db| {
            db.execute_batch("CREATE TRIGGER fail_graph BEFORE INSERT ON knowledge_graph_edges BEGIN SELECT RAISE(ABORT, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            library
                .replace_knowledge_index(
                    &[source("a", "new pear"), source("b", "new berry")],
                    &edges
                )
                .is_err()
        );
        assert_eq!(
            library.search_knowledge("apple", 1).unwrap()[0].content,
            "old apple"
        );
        assert!(library.search_knowledge("pear", 1).unwrap().is_empty());
        assert_eq!(
            library
                .knowledge_graph_neighbors(&["note:a".into()], 1)
                .unwrap(),
            ["note:b"]
        );
        assert_eq!(library.semantic_knowledge(&[1., 0.], 1).unwrap().len(), 1);
    }

    #[test]
    fn note_edit_and_delete_retract_vectors_and_reject_late_results() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        library
            .replace_knowledge_index(&[source("a", "apple")], &[])
            .unwrap();
        let old = library.knowledge_needing_embeddings().unwrap().remove(0);
        library
            .store_knowledge_embeddings(&old, &["apple".into()], &[vec![1., 0.]])
            .unwrap();
        library
            .replace_knowledge_index(&[source("a", "apple")], &[])
            .unwrap();
        assert!(library.knowledge_needing_embeddings().unwrap().is_empty());
        library
            .replace_knowledge_index(&[source("a", "banana")], &[])
            .unwrap();
        library
            .store_knowledge_embeddings(&old, &["apple".into()], &[vec![1., 0.]])
            .unwrap();
        assert!(library.semantic_knowledge(&[1., 0.], 1).unwrap().is_empty());
        assert_eq!(library.knowledge_needing_embeddings().unwrap().len(), 1);
        let current = library.knowledge_needing_embeddings().unwrap().remove(0);
        library
            .store_knowledge_embeddings(&current, &["banana".into()], &[vec![0., 1.]])
            .unwrap();
        library.replace_knowledge_index(&[], &[]).unwrap();
        assert!(library.semantic_knowledge(&[0., 1.], 1).unwrap().is_empty());
        assert!(library.search_knowledge("banana", 1).unwrap().is_empty());
    }

    #[test]
    fn graph_ranks_shared_neighbors_then_seed_rank_before_applying_limit() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let sources = ["a", "b", "c", "z", "y"].map(|id| source(id, "test"));
        let edges = [("a", "b"), ("b", "c"), ("a", "z"), ("b", "z"), ("a", "y")]
            .map(|(a, b)| (format!("note:{a}"), format!("note:{b}")));
        library.replace_knowledge_index(&sources, &edges).unwrap();
        let ids = library
            .knowledge_graph_neighbors(&["note:a".into(), "note:b".into()], 2)
            .unwrap();
        assert_eq!(ids, ["note:z", "note:y"]);
        let hits = library.knowledge_sources_by_graph_ids(&ids).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| h.source_id.as_str())
                .collect::<Vec<_>>(),
            ["z", "y"]
        );
    }
}
