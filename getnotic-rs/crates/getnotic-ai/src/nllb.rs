//! Local NLLB inference. CTranslate2 and the tokenizer are linked into the app.
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use ct2rs_sys as sys;
use getnotic_core::LibraryPaths;
use tokenizers::Tokenizer;

use crate::nllb_models::Model;

pub struct Translator {
    model: sys::Translator,
    tokenizer: Tokenizer,
}

impl Translator {
    pub fn load(paths: &LibraryPaths, model: &Model, cancel: &AtomicBool) -> Result<Self> {
        model.verify(paths, cancel)?;
        let path = model.path(paths);
        let tokenizer = Tokenizer::from_file(path.join("tokenizer.json"))
            .map_err(|error| anyhow::anyhow!("NLLB tokenizer: {error}"))?;
        let config = sys::Config {
            device: sys::Device::CPU,
            compute_type: sys::ComputeType::INT8_FLOAT32,
            num_threads_per_replica: std::thread::available_parallelism()
                .map(|n| n.get().min(4))
                .unwrap_or(1),
            ..Default::default()
        };
        let model = sys::Translator::new(path, &config)?;
        crate::error::check_cancelled(cancel)?;
        Ok(Self { model, tokenizer })
    }

    pub fn translate(
        &self,
        text: &str,
        source: &str,
        target: &str,
        cancel: &AtomicBool,
    ) -> Result<String> {
        crate::error::check_cancelled(cancel)?;
        let target =
            language_code(target).context("NLLB does not support the selected target language")?;
        let source = if source.trim().is_empty() || source.eq_ignore_ascii_case("auto") {
            let detected = whatlang::detect(text).filter(|info| info.is_reliable())
                .context("NLLB could not detect the source language. Select a source language before translating.")?;
            language_code(detected.lang().code())
        } else {
            language_code(source)
        }.context("NLLB does not support the selected source language")?;
        // NLLB's exported post-processor fixes English; supply language tokens ourselves.
        let encoded = self
            .tokenizer
            .encode(text, false)
            .map_err(|error| anyhow::anyhow!("NLLB tokenization: {error}"))?;
        let mut tokens = encoded.get_tokens().to_vec();
        ensure!(
            tokens.len() + 2 <= 512,
            "NLLB input exceeds 512 tokens; split the sentence before translating"
        );
        tokens.insert(0, source.into());
        tokens.push("</s>".into());
        let options = sys::TranslationOptions {
            beam_size: 1,
            no_repeat_ngram_size: 3,
            max_input_length: 0,
            max_decoding_length: decoding_limit(tokens.len()),
            return_end_token: true,
            ..Default::default()
        };
        let results = self.model.translate_batch_with_target_prefix(
            &[tokens],
            &[vec![target]],
            &options,
            Some(&mut |_| cancel.load(Ordering::Relaxed)),
        )?;
        crate::error::check_cancelled(cancel)?;
        let output = results
            .first()
            .and_then(|r| r.output())
            .context("NLLB returned no translation")?;
        let output = completed_tokens(output, target)?;
        let ids = output
            .iter()
            .map(|token| {
                self.tokenizer
                    .token_to_id(token)
                    .context("NLLB returned an unknown token")
            })
            .collect::<Result<Vec<_>>>()?;
        let translated = self
            .tokenizer
            .decode(&ids, true)
            .map_err(|error| anyhow::anyhow!("NLLB decoding: {error}"))?;
        ensure!(
            !translated.trim().is_empty(),
            "NLLB returned an empty translation"
        );
        Ok(translated.trim().to_string())
    }
}

fn decoding_limit(input_tokens: usize) -> usize {
    input_tokens.saturating_mul(4).clamp(64, 512)
}

fn completed_tokens<'a>(tokens: &'a [String], target: &str) -> Result<&'a [String]> {
    ensure!(
        tokens.last().is_some_and(|token| token == "</s>"),
        "NLLB translation did not complete"
    );
    let start = usize::from(tokens.first().is_some_and(|token| token == target));
    Ok(&tokens[start..tokens.len() - 1])
}

/// BCP-47/ISO codes from the app, and unambiguous ISO-639-3 codes from whatlang.
pub fn language_code(code: &str) -> Option<&'static str> {
    let normalized = code.trim().to_lowercase().replace('_', "-");
    if let Some(token) = LANGUAGES
        .iter()
        .find(|t| t.to_lowercase().replace('_', "-") == normalized)
    {
        return Some(*token);
    }
    let mapped = match normalized.as_str() {
        "zh-hant" | "zh-tw" | "zh-hk" => "zho_Hant",
        "zh" | "zh-hans" | "zh-cn" | "cmn" | "zho" => "zho_Hans",
        _ => match normalized.split('-').next()? {
            "en" => "eng_Latn",
            "es" => "spa_Latn",
            "ja" => "jpn_Jpan",
            "ko" => "kor_Hang",
            "fr" => "fra_Latn",
            "de" => "deu_Latn",
            "ar" | "ara" => "arb_Arab",
            "ms" | "msa" => "zsm_Latn",
            "id" => "ind_Latn",
            "vi" => "vie_Latn",
            "ru" => "rus_Cyrl",
            "hi" => "hin_Deva",
            "af" => "afr_Latn",
            "sq" | "sqi" => "als_Latn",
            "az" | "aze" => "azj_Latn",
            "eu" => "eus_Latn",
            "be" => "bel_Cyrl",
            "bn" => "ben_Beng",
            "bs" => "bos_Latn",
            "bg" => "bul_Cyrl",
            "ca" => "cat_Latn",
            "hr" => "hrv_Latn",
            "cs" => "ces_Latn",
            "da" => "dan_Latn",
            "nl" => "nld_Latn",
            "et" => "est_Latn",
            "fi" => "fin_Latn",
            "gl" => "glg_Latn",
            "el" => "ell_Grek",
            "gu" => "guj_Gujr",
            "he" => "heb_Hebr",
            "hu" => "hun_Latn",
            "it" => "ita_Latn",
            "kn" => "kan_Knda",
            "kk" => "kaz_Cyrl",
            "lv" | "lav" => "lvs_Latn",
            "lt" => "lit_Latn",
            "mk" => "mkd_Cyrl",
            "ml" => "mal_Mlym",
            "mr" => "mar_Deva",
            "no" | "nb" => "nob_Latn",
            "fa" | "fas" => "pes_Arab",
            "pl" => "pol_Latn",
            "pt" => "por_Latn",
            "pa" => "pan_Guru",
            "ro" => "ron_Latn",
            "sr" => "srp_Cyrl",
            "sk" => "slk_Latn",
            "sl" => "slv_Latn",
            "sw" | "swa" => "swh_Latn",
            "sv" => "swe_Latn",
            "tl" | "fil" => "tgl_Latn",
            "ta" => "tam_Taml",
            "te" => "tel_Telu",
            "th" => "tha_Thai",
            "tr" => "tur_Latn",
            "uk" => "ukr_Cyrl",
            "ur" => "urd_Arab",
            "cy" => "cym_Latn",
            "yue" => "yue_Hant",
            "km" => "khm_Khmr",
            "my" => "mya_Mymr",
            "bo" => "bod_Tibt",
            "mn" | "mon" => "khk_Cyrl",
            "ug" => "uig_Arab",
            base => {
                let mut matches = LANGUAGES
                    .iter()
                    .filter(|t| t.split('_').next() == Some(base));
                let token = *matches.next()?;
                return matches.next().is_none().then_some(token);
            }
        },
    };
    Some(mapped)
}

// FLORES language tokens from the pinned NLLB model card.
const LANGUAGES: &[&str] = &[
    "ace_Arab", "ace_Latn", "acm_Arab", "acq_Arab", "aeb_Arab", "afr_Latn", "ajp_Arab", "aka_Latn",
    "amh_Ethi", "apc_Arab", "arb_Arab", "ars_Arab", "ary_Arab", "arz_Arab", "asm_Beng", "ast_Latn",
    "awa_Deva", "ayr_Latn", "azb_Arab", "azj_Latn", "bak_Cyrl", "bam_Latn", "ban_Latn", "bel_Cyrl",
    "bem_Latn", "ben_Beng", "bho_Deva", "bjn_Arab", "bjn_Latn", "bod_Tibt", "bos_Latn", "bug_Latn",
    "bul_Cyrl", "cat_Latn", "ceb_Latn", "ces_Latn", "cjk_Latn", "ckb_Arab", "crh_Latn", "cym_Latn",
    "dan_Latn", "deu_Latn", "dik_Latn", "dyu_Latn", "dzo_Tibt", "ell_Grek", "eng_Latn", "epo_Latn",
    "est_Latn", "eus_Latn", "ewe_Latn", "fao_Latn", "pes_Arab", "fij_Latn", "fin_Latn", "fon_Latn",
    "fra_Latn", "fur_Latn", "fuv_Latn", "gla_Latn", "gle_Latn", "glg_Latn", "grn_Latn", "guj_Gujr",
    "hat_Latn", "hau_Latn", "heb_Hebr", "hin_Deva", "hne_Deva", "hrv_Latn", "hun_Latn", "hye_Armn",
    "ibo_Latn", "ilo_Latn", "ind_Latn", "isl_Latn", "ita_Latn", "jav_Latn", "jpn_Jpan", "kab_Latn",
    "kac_Latn", "kam_Latn", "kan_Knda", "kas_Arab", "kas_Deva", "kat_Geor", "knc_Arab", "knc_Latn",
    "kaz_Cyrl", "kbp_Latn", "kea_Latn", "khm_Khmr", "kik_Latn", "kin_Latn", "kir_Cyrl", "kmb_Latn",
    "kon_Latn", "kor_Hang", "kmr_Latn", "lao_Laoo", "lvs_Latn", "lij_Latn", "lim_Latn", "lin_Latn",
    "lit_Latn", "lmo_Latn", "ltg_Latn", "ltz_Latn", "lua_Latn", "lug_Latn", "luo_Latn", "lus_Latn",
    "mag_Deva", "mai_Deva", "mal_Mlym", "mar_Deva", "min_Latn", "mkd_Cyrl", "plt_Latn", "mlt_Latn",
    "mni_Beng", "khk_Cyrl", "mos_Latn", "mri_Latn", "zsm_Latn", "mya_Mymr", "nld_Latn", "nno_Latn",
    "nob_Latn", "npi_Deva", "nso_Latn", "nus_Latn", "nya_Latn", "oci_Latn", "gaz_Latn", "ory_Orya",
    "pag_Latn", "pan_Guru", "pap_Latn", "pol_Latn", "por_Latn", "prs_Arab", "pbt_Arab", "quy_Latn",
    "ron_Latn", "run_Latn", "rus_Cyrl", "sag_Latn", "san_Deva", "sat_Beng", "scn_Latn", "shn_Mymr",
    "sin_Sinh", "slk_Latn", "slv_Latn", "smo_Latn", "sna_Latn", "snd_Arab", "som_Latn", "sot_Latn",
    "spa_Latn", "als_Latn", "srd_Latn", "srp_Cyrl", "ssw_Latn", "sun_Latn", "swe_Latn", "swh_Latn",
    "szl_Latn", "tam_Taml", "tat_Cyrl", "tel_Telu", "tgk_Cyrl", "tgl_Latn", "tha_Thai", "tir_Ethi",
    "taq_Latn", "taq_Tfng", "tpi_Latn", "tsn_Latn", "tso_Latn", "tuk_Latn", "tum_Latn", "tur_Latn",
    "twi_Latn", "tzm_Tfng", "uig_Arab", "ukr_Cyrl", "umb_Latn", "urd_Arab", "uzn_Latn", "vec_Latn",
    "vie_Latn", "war_Latn", "wol_Latn", "xho_Latn", "ydd_Hebr", "yor_Latn", "yue_Hant", "zho_Hans",
    "zho_Hant", "zul_Latn",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tags_preserve_scripts_and_reject_unknowns() {
        for (code, expected) in [
            ("en-US", "eng_Latn"),
            ("zh_Hant", "zho_Hant"),
            ("zh-CN", "zho_Hans"),
            ("yue", "yue_Hant"),
            ("cmn", "zho_Hans"),
            ("eng", "eng_Latn"),
            ("fra_Latn", "fra_Latn"),
            ("pt-BR", "por_Latn"),
        ] {
            assert_eq!(language_code(code), Some(expected));
        }
        for code in ["auto", "", "unknown", "ace", "zh-Fake"] {
            assert_eq!(language_code(code), None, "{code}");
        }
        assert!(
            LANGUAGES
                .iter()
                .all(|code| language_code(code) == Some(*code))
        );
    }

    #[test]
    fn incomplete_output_is_not_saved_as_a_success() {
        let tokens = |s: &[&str]| s.iter().map(|t| (*t).to_string()).collect::<Vec<_>>();
        let complete = tokens(&["eng_Latn", "▁Hello", "</s>"]);
        assert_eq!(
            completed_tokens(&complete, "eng_Latn").unwrap(),
            &["▁Hello"]
        );
        assert!(completed_tokens(&tokens(&["eng_Latn", "▁Hello"]), "eng_Latn").is_err());
        assert!(completed_tokens(&[], "eng_Latn").is_err());
    }

    #[test]
    fn decoding_limit_scales_with_input_and_stays_bounded() {
        assert_eq!(decoding_limit(5), 64);
        assert_eq!(decoding_limit(40), 160);
        assert_eq!(decoding_limit(usize::MAX), 512);
    }
}
