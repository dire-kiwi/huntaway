//! The language servers the board knows how to run (apps/server/src/lsp/servers.ts): for a language, the programs to
//! look for on the host, in order, and what to say when none is there. Pure: finding one is `LanguageServers`'.

use huntaway_protocol::domain::learning_guide::{LANGUAGE_SERVERS, LanguageServerSpec};
use serde_json::{Value, json};

/// A program that is a language server, as it's looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub command: &'static str,
    pub args: &'static [&'static str],
    /// It may be the repository's own: `node_modules/.bin/<command>` there is tried before the host's PATH.
    pub local: bool,
    /// Only the repository's own, and only when its `typescript` package is version 7 or later.
    pub typescript7: bool,
}

const fn c(command: &'static str, args: &'static [&'static str]) -> Candidate {
    Candidate {
        command,
        args,
        local: false,
        typescript7: false,
    }
}

const fn local(command: &'static str, args: &'static [&'static str]) -> Candidate {
    Candidate {
        command,
        args,
        local: true,
        typescript7: false,
    }
}

/// How a server the contract names is found and started on a host.
#[derive(Debug, Clone, Copy)]
pub struct ServerSpec {
    pub spec: &'static LanguageServerSpec,
    pub candidates: &'static [Candidate],
    /// What to install for it, said when no candidate is found.
    pub install: &'static str,
}

impl ServerSpec {
    pub fn id(&self) -> &'static str {
        self.spec.id
    }

    pub fn name(&self) -> &'static str {
        self.spec.name
    }

    /// Its `initializationOptions`, given the folders it works in; None for the client's own.
    pub fn options(&self, _repo: &str, work: &str) -> Option<Value> {
        // rust-analyzer's checks build into a folder of the thread's own: the repository is read, never written.
        (self.spec.id == "rust")
            .then(|| json!({ "cargo": { "targetDir": format!("{work}/.lsp/rust-target") } }))
    }
}

const TYPESCRIPT: &[Candidate] = &[
    Candidate {
        command: "tsc",
        args: &["--lsp", "--stdio"],
        local: true,
        typescript7: true,
    },
    local("typescript-language-server", &["--stdio"]),
    local("tsgo", &["--lsp", "--stdio"]),
    local("vtsls", &["--stdio"]),
];

const RUST: &[Candidate] = &[c("rust-analyzer", &[])];
const GO: &[Candidate] = &[c("gopls", &[])];
const PYTHON: &[Candidate] = &[
    c("basedpyright-langserver", &["--stdio"]),
    c("pyright-langserver", &["--stdio"]),
    c("pylsp", &[]),
];
const CLANGD: &[Candidate] = &[c("clangd", &[])];

fn how(id: &str) -> (&'static [Candidate], &'static str) {
    match id {
        "typescript" => (
            TYPESCRIPT,
            "typescript 7 or later in the project (its tsc is one), or typescript-language-server (npm install -g typescript-language-server typescript)",
        ),
        "rust" => (RUST, "rust-analyzer (rustup component add rust-analyzer)"),
        "go" => (GO, "gopls (go install golang.org/x/tools/gopls@latest)"),
        "python" => (
            PYTHON,
            "pyright (npm install -g pyright) or python-lsp-server",
        ),
        _ => (CLANGD, "clangd"),
    }
}

/// The server for a language; None when the board knows none.
pub fn server_for(language: &str) -> Option<ServerSpec> {
    let spec = LANGUAGE_SERVERS
        .iter()
        .find(|s| s.languages.contains(&language))?;
    let (candidates, install) = how(spec.id);
    Some(ServerSpec {
        spec,
        candidates,
        install,
    })
}

/// A package's major version from its `package.json` text; None when it can't be read.
pub fn major_of(package_json: &str) -> Option<u64> {
    let re = regex::Regex::new(r#""version"\s*:\s*"(\d+)\."#).ok()?;
    re.captures(package_json)?[1].parse().ok()
}

#[cfg(test)]
mod tests {
    //! framing.test.ts's "the language servers the board knows".
    use super::*;

    #[test]
    fn one_for_a_language_by_the_protocols_name() {
        assert_eq!(
            server_for("typescriptreact").map(|s| s.id()),
            Some("typescript")
        );
        assert_eq!(server_for("rust").map(|s| s.name()), Some("rust-analyzer"));
        assert_eq!(server_for("cpp").map(|s| s.id()), Some("clangd"));
        assert!(server_for("markdown").is_none());
        assert_eq!(
            server_for("rust").unwrap().options("/r", "/w"),
            Some(json!({ "cargo": { "targetDir": "/w/.lsp/rust-target" } }))
        );
        assert_eq!(server_for("go").unwrap().options("/r", "/w"), None);
    }

    #[test]
    fn reads_a_packages_major_version() {
        assert_eq!(
            major_of(r#"{ "name": "typescript", "version": "7.0.2" }"#),
            Some(7)
        );
        assert_eq!(major_of(r#"{"version":"5.9.3"}"#), Some(5));
        assert_eq!(major_of("{}"), None);
    }
}
