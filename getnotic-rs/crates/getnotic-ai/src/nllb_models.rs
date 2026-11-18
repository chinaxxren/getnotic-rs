//! Pinned NLLB CTranslate2 exports, downloaded only through model management.
use crate::download::{self, DownloadSpec};
use anyhow::{Result, ensure};
use getnotic_core::LibraryPaths;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

pub struct Model {
    pub id: &'static str,
    pub display_name: &'static str,
    repo: &'static str,
    revision: &'static str,
    files: &'static [(&'static str, u64, &'static str)],
}

pub const MODELS: [Model; 2] = [
    Model {
        id: "nllb-200-600m-int8",
        display_name: "NLLB-200 600M · INT8",
        repo: "JustFrederik/nllb-200-distilled-600M-ct2-int8",
        revision: "302d78f00e6fdb50a1064059df7c392b735e9d05",
        files: &[
            (
                "config.json",
                159,
                "0c2f6fa2057c7264d052fb4a62ba3476eeae70487acddfa8e779a53a00cbf44c",
            ),
            (
                "model.bin",
                622595991,
                "ed1beaf75134de7505315a5223162f56acff397eff6b50638a500d3936fe707b",
            ),
            (
                "shared_vocabulary.txt",
                2568098,
                "a132a83330f45514c2476eb81d1d69b3c41762264d16ce0a7ea982e5d6c728e5",
            ),
            (
                "tokenizer.json",
                17331176,
                "e316b82de11d0f951f370943b3c438311629547285129b0b81dadabd01bca665",
            ),
        ],
    },
    Model {
        id: "nllb-200-1.3b-int8",
        display_name: "NLLB-200 1.3B · INT8",
        repo: "OpenNMT/nllb-200-distilled-1.3B-ct2-int8",
        revision: "70f572adafa4794890ce7826156a4209717855af",
        files: &[
            (
                "config.json",
                1071,
                "bb11352c2579e31d4251500cd3d813beb6ab083c8a60268db52e9698c1c9cda2",
            ),
            (
                "model.bin",
                1377755738,
                "89dc4b9eb7f4dcd3ff36023c9b1c55fcecb47ddc0df97ab31b068ef9cf194940",
            ),
            (
                "shared_vocabulary.json",
                5921176,
                "af53bfd0e6f726209e7325e45b87ab3b14e5856f7d42d7b9be91de3287c45267",
            ),
            (
                "tokenizer.json",
                17331176,
                "e316b82de11d0f951f370943b3c438311629547285129b0b81dadabd01bca665",
            ),
        ],
    },
];

pub fn entry(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

impl Model {
    pub fn size_bytes(&self) -> u64 {
        self.files.iter().map(|(_, size, _)| size).sum()
    }

    pub fn path(&self, paths: &LibraryPaths) -> PathBuf {
        paths.models_dir().join(self.id)
    }

    fn specs(&self, paths: &LibraryPaths) -> Vec<DownloadSpec> {
        self.files
            .iter()
            .map(|(name, size, hash)| DownloadSpec {
                url: format!(
                    "https://huggingface.co/{}/resolve/{}/{}",
                    self.repo, self.revision, name
                ),
                size: *size,
                sha256: (*hash).into(),
                dest: self.path(paths).join(name),
            })
            .collect()
    }

    pub fn is_installed(&self, paths: &LibraryPaths) -> bool {
        self.specs(paths).iter().all(|spec| {
            std::fs::metadata(&spec.dest).is_ok_and(|m| m.is_file() && m.len() == spec.size)
                && download::read_sidecar(&spec.dest).as_deref() == Some(spec.sha256.as_str())
        })
    }

    pub fn verify(&self, paths: &LibraryPaths, cancel: &AtomicBool) -> Result<()> {
        for spec in self.specs(paths) {
            crate::error::check_cancelled(cancel)?;
            ensure!(
                std::fs::metadata(&spec.dest).is_ok_and(|m| m.is_file() && m.len() == spec.size),
                "NLLB file missing or incomplete: {}. Download the model in Settings → Models → Translation model.",
                spec.dest.display()
            );
            if download::read_sidecar(&spec.dest).as_deref() != Some(spec.sha256.as_str()) {
                ensure!(
                    download::sha256_file(&spec.dest, Some(cancel))? == spec.sha256,
                    "NLLB integrity check failed: {}",
                    spec.dest.display()
                );
                download::write_sidecar(&spec.dest, &spec.sha256)?;
            }
        }
        Ok(())
    }

    pub fn download(
        &self,
        paths: &LibraryPaths,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<()> {
        let total = self.size_bytes();
        let mut completed = 0;
        for spec in self.specs(paths) {
            download::download(&spec, cancel, &mut |done, _| {
                progress(completed + done, total)
            })?;
            completed += spec.size;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nllb_downloads_pin_every_file_and_require_the_complete_directory() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path());
        for model in &MODELS {
            let specs = model.specs(&paths);
            assert_eq!(specs.len(), 4);
            assert!(
                specs
                    .iter()
                    .all(|s| download::source_refusal(&s.url, &s.sha256, false).is_none())
            );
            assert!(!model.is_installed(&paths));
        }
        static FILES: &[(&str, u64, &str)] = &[
            (
                "config.json",
                3,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                "model.bin",
                3,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
        ];
        let model = Model {
            id: "fixture",
            display_name: "fixture",
            repo: "test/test",
            revision: "",
            files: FILES,
        };
        std::fs::create_dir_all(model.path(&paths)).unwrap();
        std::fs::write(model.path(&paths).join("config.json"), b"abc").unwrap();
        assert!(model.verify(&paths, &AtomicBool::new(false)).is_err());
        assert!(!model.is_installed(&paths));
        std::fs::write(model.path(&paths).join("model.bin"), b"bad").unwrap();
        assert!(model.verify(&paths, &AtomicBool::new(false)).is_err());
        std::fs::write(model.path(&paths).join("model.bin"), b"abc").unwrap();
        model.verify(&paths, &AtomicBool::new(false)).unwrap();
        assert!(model.is_installed(&paths));
        std::fs::write(model.path(&paths).join("model.bin"), b"incomplete").unwrap();
        assert!(!model.is_installed(&paths));
    }
}
