//! The speech models that can be downloaded: transcribe.cpp's, each at one revision and with its checksum.

pub struct Model {
    pub id: String,
    pub url: String,
    pub name: &'static str,
    pub description: &'static str,
    pub filename: String,
    pub size: i64,
    pub sha256: String,
    pub languages: Vec<String>,
    pub recommended: bool,
}

const WHISPER: &str = "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr gl gu haw ha he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk tl tr tt uk ur uz vi yi yo zh";

/// Slug, revision, name, what it is good for, size, checksum, languages, and whether it is one to begin with.
type Row = (&'static str, &'static str, &'static str, &'static str, i64, &'static str, &'static str, bool);
#[rustfmt::skip]
const ROWS: [Row; 5] = [
    ("parakeet-unified-en-0.6b", "7e948f21b7bdbac698d3318db9d350f1096f3b6c", "Parakeet Unified English 0.6B", "The best all-round choice", 731_357_568, "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795", "en", true),
    ("nemotron-3.5-asr-streaming-0.6b", "6d44e540bc31b0de1dbe174a3cea87f53a7f22fb", "Nemotron Streaming 3.5", "Fast and accurate in many languages", 751_094_240, "b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c", "en es fr it pt nl de tr ru ar hi ja ko vi uk pl sv cs nb da bg fi hr sk zh hu ro et", true),
    ("canary-180m-flash", "46b86384d1db59108d6e060a0fc00924cb58499f", "Canary 180M Flash", "Small and fast, on any hardware", 218_447_648, "f942ab746040b531a29ab78ca3afc8dc9564efd8e4c942b5541e53644be9c408", "en de es fr", false),
    ("whisper-small", "c0214bd34be9296695486f838e0142f900803159", "Whisper Small", "The most languages, in a small model; slower than the others", 269_751_136, "9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860", WHISPER, false),
    ("moonshine-base", "3ef112378a8cf46ac8b278d9bfa2d15c846704b8", "Moonshine Base", "The smallest download", 77_476_480, "7f0027dfd857d310b63a85ef57cadf183da712cc374f85a648f8bc18aaa2efc8", "en", false),
];

pub fn all() -> Vec<Model> {
    let model = |(slug, revision, name, description, size, sha256, languages, recommended): Row| {
        let (id, filename) = (format!("handy-computer/{slug}-gguf"), format!("{slug}-Q8_0.gguf"));
        Model {
            url: format!("https://huggingface.co/{id}/resolve/{revision}/{filename}"),
            id,
            name,
            description,
            filename,
            size,
            sha256: sha256.into(),
            languages: languages.split(' ').map(str::to_owned).collect(),
            recommended,
        }
    };
    ROWS.into_iter().map(model).collect()
}
