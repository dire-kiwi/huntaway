//! The speech models a host can download for dictation (HE-89; apps/server/src/speech/catalog.ts): a few from T3
//! Code's catalog, which is `@handy-computer/models` (transcribe.cpp's GGUF builds on Hugging Face, each pinned to a
//! revision with its size and SHA-256). To add one, copy its entry from there (and to catalog.ts); the file is
//! downloaded from `https://huggingface.co/<id>/resolve/<revision>/<filename>`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModel {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<String>,
    pub recommended: bool,
}

const WHISPER_LANGUAGES: &str = "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr gl gu haw ha he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk tl tr tt uk ur uz vi yi yo zh";

#[allow(clippy::too_many_arguments)]
fn model(
    id: &str,
    revision: &str,
    name: &str,
    description: &str,
    filename: &str,
    size: u64,
    sha256: &str,
    languages: &str,
    recommended: bool,
) -> CatalogModel {
    CatalogModel {
        id: id.into(),
        revision: revision.into(),
        name: name.into(),
        description: description.into(),
        filename: filename.into(),
        size,
        sha256: sha256.into(),
        languages: languages.split(' ').map(String::from).collect(),
        recommended,
    }
}

/// In the order Settings lists them: the recommended first.
pub fn catalog() -> Vec<CatalogModel> {
    vec![
        model(
            "handy-computer/parakeet-unified-en-0.6b-gguf",
            "7e948f21b7bdbac698d3318db9d350f1096f3b6c",
            "Parakeet Unified English 0.6B",
            "The best all-round choice",
            "parakeet-unified-en-0.6b-Q8_0.gguf",
            731_357_568,
            "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795",
            "en",
            true,
        ),
        model(
            "handy-computer/nemotron-3.5-asr-streaming-0.6b-gguf",
            "6d44e540bc31b0de1dbe174a3cea87f53a7f22fb",
            "Nemotron Streaming 3.5",
            "Fast and accurate in many languages",
            "nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf",
            751_094_240,
            "b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c",
            "en es fr it pt nl de tr ru ar hi ja ko vi uk pl sv cs nb da bg fi hr sk zh hu ro et",
            true,
        ),
        model(
            "handy-computer/canary-180m-flash-gguf",
            "46b86384d1db59108d6e060a0fc00924cb58499f",
            "Canary 180M Flash",
            "Small and fast, on any hardware",
            "canary-180m-flash-Q8_0.gguf",
            218_447_648,
            "f942ab746040b531a29ab78ca3afc8dc9564efd8e4c942b5541e53644be9c408",
            "en de es fr",
            false,
        ),
        model(
            "handy-computer/whisper-small-gguf",
            "c0214bd34be9296695486f838e0142f900803159",
            "Whisper Small",
            "The most languages, in a small model; slower than the others",
            "whisper-small-Q8_0.gguf",
            269_751_136,
            "9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860",
            WHISPER_LANGUAGES,
            false,
        ),
        model(
            "handy-computer/moonshine-base-gguf",
            "3ef112378a8cf46ac8b278d9bfa2d15c846704b8",
            "Moonshine Base",
            "The smallest download",
            "moonshine-base-Q8_0.gguf",
            77_476_480,
            "7f0027dfd857d310b63a85ef57cadf183da712cc374f85a648f8bc18aaa2efc8",
            "en",
            false,
        ),
    ]
}

/// Where a model is downloaded from.
pub fn model_url(m: &CatalogModel) -> String {
    format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        m.id, m.revision, m.filename
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_the_ts_servers() {
        let c = catalog();
        assert_eq!(c.len(), 5);
        assert_eq!(
            model_url(&c[4]),
            "https://huggingface.co/handy-computer/moonshine-base-gguf/resolve/3ef112378a8cf46ac8b278d9bfa2d15c846704b8/moonshine-base-Q8_0.gguf"
        );
        assert_eq!(c[3].languages.len(), 99);
        assert_eq!(c[1].languages.len(), 28);
    }
}
