//! [`DocsToolbox`]: the Rerun docs for this viewer's version, for a model-API agent to read.
//!
//! The viewer fetches the files itself. A provider-hosted fetch tool (e.g. Anthropic's
//! `web_fetch`) only fetches URLs that already appeared in the conversation, so it cannot read a
//! docs path that the model builds.

use futures::future::BoxFuture;
use re_agent_tools::{AgentToolbox, ToolDefinition, ToolEffect, ToolError, ToolOutput};
use re_build_info::CrateVersion;
use re_http::{BufferedResponse, SMALL_REQUEST_TIMEOUT, StatusCode, Url};
use serde_json::{Map, Value, json};

/// The one tool of [`DocsToolbox`].
pub const DOCS_READ: &str = "docs_read";

/// Serves `docs/` of the `rerun-io/rerun` repository, at `<ref>/docs/<path>` below this.
const RAW_REPOSITORY_URL: &str = "https://raw.githubusercontent.com/rerun-io/rerun";

/// Longest `path` accepted. The longest docs path is under 100 bytes.
const MAX_PATH_LEN: usize = 256;

/// Largest file returned. The largest docs file, `snippets/INDEX.md`, is about 150 KiB.
const MAX_FILE_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
enum DocsError {
    #[error("Unknown tool `{name}`")]
    UnknownTool { name: String },

    #[error("Missing the `path` argument")]
    MissingPath,

    #[error("The `path` argument must be a string")]
    PathNotAString,

    #[error(
        "Invalid docs path `{path}`: give a file path relative to `docs/`, \
         e.g. `content/agents/mcp.md`, without `..` or a URL"
    )]
    InvalidPath { path: String },

    #[error("Failed to build the URL of the docs file `{path}`: {err}")]
    InvalidUrl {
        path: DocsPath,
        err: url::ParseError,
    },

    #[error("Failed to fetch the docs file: {err}\nURL: {url}")]
    Fetch { err: re_http::Error, url: Url },

    #[error(
        "There is no docs file `{path}` for Rerun {git_ref}. \
         Check the path: pages are under `content/`, snippets under `snippets/all/`"
    )]
    NotFound { path: DocsPath, git_ref: String },

    #[error("Failed to fetch the docs file: HTTP {status}\nURL: {url}")]
    Status { status: StatusCode, url: Url },

    #[error("The docs file `{path}` is larger than {} bytes", MAX_FILE_BYTES)]
    TooLarge { path: DocsPath },

    #[error("The docs file `{path}` is not text")]
    NotText {
        path: DocsPath,
        source: std::string::FromUtf8Error,
    },
}

/// A file path relative to `docs/` of the repository, from [`normalize_path`].
///
/// Its segments are non-empty, not `.` or `..`, and only hold ASCII letters, digits, `.`, `_`,
/// and `-`, so it cannot leave `docs/` and needs no escaping in a URL.
#[derive(Clone, Debug)]
struct DocsPath(String);

impl std::fmt::Display for DocsPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Fetches files of the Rerun docs through [`DOCS_READ`].
pub struct DocsToolbox {
    /// The git tag or branch of `rerun-io/rerun` to read from, see [`git_ref`].
    git_ref: String,
    definition: ToolDefinition,
}

impl DocsToolbox {
    /// The docs for the version of this viewer.
    pub fn for_this_viewer() -> Self {
        Self::new(git_ref_of_this_viewer())
    }

    fn new(git_ref: String) -> Self {
        let definition = definition(&git_ref);
        Self {
            git_ref,
            definition,
        }
    }

    fn url(&self, arguments: &Map<String, Value>) -> Result<(DocsPath, Url), DocsError> {
        let path = arguments
            .get("path")
            .ok_or(DocsError::MissingPath)?
            .as_str()
            .ok_or(DocsError::PathNotAString)?;
        let path = normalize_path(path)?;
        let url = format!("{RAW_REPOSITORY_URL}/{}/docs/{path}", self.git_ref);
        match Url::parse(&url) {
            Ok(url) => Ok((path, url)),
            Err(err) => Err(DocsError::InvalidUrl { path, err }),
        }
    }
}

impl AgentToolbox for DocsToolbox {
    fn definitions(&self) -> Vec<ToolDefinition> {
        vec![self.definition.clone()]
    }

    fn requires_approval(&self, _name: &str, _arguments: &Map<String, Value>) -> bool {
        self.definition.effect.requires_approval()
    }

    fn call(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> BoxFuture<'static, Result<Vec<ToolOutput>, ToolError>> {
        let request = if name == DOCS_READ {
            self.url(&arguments)
        } else {
            Err(DocsError::UnknownTool {
                name: name.to_owned(),
            })
        };
        let (path, url) = match request {
            Ok(request) => request,
            Err(err) => return Box::pin(std::future::ready(Err(err.into()))),
        };

        let response = re_http::fetch(
            re_http::client()
                .get(url.clone())
                .timeout(SMALL_REQUEST_TIMEOUT),
        );

        let git_ref = self.git_ref.clone();
        Box::pin(async move {
            let text = handle_response(response.await, &path, &url, &git_ref)?;
            Ok(vec![ToolOutput::Text(text)])
        })
    }
}

/// The git ref of `rerun-io/rerun` whose docs describe this viewer, see [`git_ref`].
pub fn git_ref_of_this_viewer() -> String {
    git_ref(CrateVersion::LOCAL)
}

/// The git ref of `rerun-io/rerun` whose docs describe `version`.
///
/// A release reads from its tag, e.g. `0.45.0`. Any other build (alpha, rc, dev) reads from
/// `main`, the closest match to unreleased code.
fn git_ref(version: CrateVersion<'_>) -> String {
    if version.is_release() {
        version.to_string()
    } else {
        "main".to_owned()
    }
}

/// The path relative to `docs/`, or an error if it could leave `docs/` or is not a plain path.
///
/// A leading `/` or `docs/` is dropped, so that a path copied from the repository also works.
fn normalize_path(input: &str) -> Result<DocsPath, DocsError> {
    let invalid = || DocsError::InvalidPath {
        path: input.chars().take(MAX_PATH_LEN).collect(),
    };
    if MAX_PATH_LEN < input.len() {
        return Err(invalid());
    }

    let trimmed = input.trim().trim_start_matches('/');
    let trimmed = trimmed.strip_prefix("docs/").unwrap_or(trimmed);

    let is_plain_segment = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if trimmed.split('/').all(is_plain_segment) {
        Ok(DocsPath(trimmed.to_owned()))
    } else {
        Err(invalid())
    }
}

fn handle_response(
    response: Result<BufferedResponse, re_http::Error>,
    path: &DocsPath,
    url: &Url,
    git_ref: &str,
) -> Result<String, DocsError> {
    let response = response.map_err(|err| DocsError::Fetch {
        err,
        url: url.clone(),
    })?;
    if response.status == StatusCode::NOT_FOUND {
        return Err(DocsError::NotFound {
            path: path.clone(),
            git_ref: git_ref.to_owned(),
        });
    }
    if !response.is_success() {
        return Err(DocsError::Status {
            status: response.status,
            url: url.clone(),
        });
    }
    if MAX_FILE_BYTES < response.bytes.len() {
        return Err(DocsError::TooLarge { path: path.clone() });
    }
    String::from_utf8(response.bytes.into()).map_err(|source| DocsError::NotText {
        path: path.clone(),
        source,
    })
}

fn definition(git_ref: &str) -> ToolDefinition {
    let description = format!(
        "Read a file of the Rerun documentation for this viewer's version (`{git_ref}` of \
         <https://github.com/rerun-io/rerun>), by its path relative to `docs/`. \
         Use this instead of fetching the docs from the web.\n\
         - Pages: `content/<section>/<name>.md` is the page `rerun.com/docs/<section>/<name>`, \
         e.g. `content/agents/mcp.md`. Types (archetypes, components, views) are under \
         `content/reference/types/`, the CLI is `content/reference/cli.md`.\n\
         - Code snippets: start from `snippets/INDEX.md`, which lists every snippet. \
         They are at `snippets/all/<category>/<name>.{{py,rs,cpp}}`."
    );
    let input_schema = json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "A file path relative to `docs/`, e.g. `content/agents/mcp.md` or `snippets/INDEX.md`.",
            },
        },
        "required": ["path"],
        "additionalProperties": false,
    });

    ToolDefinition {
        name: DOCS_READ.to_owned(),
        description,
        input_schema: match input_schema {
            Value::Object(schema) => schema,
            _ => Map::new(),
        },
        effect: ToolEffect::ReadOnly,
        open_world: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tag_of_a_release_and_main_otherwise() {
        assert_eq!(git_ref(CrateVersion::parse("0.45.0")), "0.45.0");
        assert_eq!(git_ref(CrateVersion::parse("0.46.0-rc.1")), "main");
        assert_eq!(git_ref(CrateVersion::parse("0.46.0-alpha.1")), "main");
    }

    #[test]
    fn builds_urls_only_below_docs() {
        let toolbox = DocsToolbox::new("0.45.0".to_owned());
        let url = |path: Value| {
            let Value::Object(arguments) = json!({ "path": path }) else {
                unreachable!()
            };
            toolbox.url(&arguments).map(|(_, url)| url)
        };

        let expected =
            "https://raw.githubusercontent.com/rerun-io/rerun/0.45.0/docs/content/agents/mcp.md";
        for path in [
            "content/agents/mcp.md",
            "/content/agents/mcp.md",
            "docs/content/agents/mcp.md",
        ] {
            assert_eq!(url(json!(path)).expect(path).as_str(), expected);
        }

        for path in [
            "",
            "../Cargo.toml",
            "content/../../Cargo.toml",
            "content//agents.md",
            "https://example.com/x.md",
            "content/agents.md?x=1",
            "content\\agents.md",
        ] {
            assert!(
                matches!(url(json!(path)), Err(DocsError::InvalidPath { .. })),
                "{path}"
            );
        }
        assert!(matches!(url(json!(3)), Err(DocsError::PathNotAString)));
    }

    #[test]
    fn reports_a_missing_file_with_the_path_and_version() {
        let url: Url = "https://example.com/x.md".parse().expect("a valid URL");
        let response = BufferedResponse {
            url: url.clone(),
            status: StatusCode::NOT_FOUND,
            headers: Default::default(),
            bytes: "404: Not Found".into(),
        };
        let path = DocsPath("content/x.md".to_owned());
        let err = handle_response(Ok(response), &path, &url, "0.45.0").expect_err("404");
        assert!(
            matches!(
                &err,
                DocsError::NotFound { path, git_ref } if path.0 == "content/x.md" && git_ref == "0.45.0"
            ),
            "{err}"
        );
    }
}
