use std::io::{Write as _, stdin, stdout};
use std::ops::ControlFlow;

use cargo_metadata::semver::Version;
use url::Url;

use super::meili::{MasterKey, SearchClient};
use super::{DEFAULT_INDEX, ingest, meili};

/// Simple terminal search client
#[derive(argh::FromArgs)]
#[argh(subcommand, name = "repl")]
pub struct Repl {
    /// name of the meilisearch index to create/query
    #[argh(positional, default = "DEFAULT_INDEX.into()")]
    index_name: String,

    #[argh(switch, description = "ingest before starting the repl")]
    ingest: bool,

    /// meilisearch URL
    #[argh(option, long = "url")]
    meilisearch_url: Option<Url>,

    /// meilisearch master key (must support both read and write)
    #[argh(option, long = "master-key", default = "MasterKey::default()")]
    meilisearch_master_key: MasterKey,

    /// release version to use in URLs
    #[argh(option, long = "release-version")]
    release_version: Option<Version>,
}

impl Repl {
    pub fn run(self) -> anyhow::Result<()> {
        let client = meili::connect(
            self.meilisearch_url.clone(),
            self.meilisearch_master_key.clone(),
        )?;

        if self.ingest {
            let documents = ingest::run(self.release_version.clone())?;
            client.index(&self.index_name, &documents)?;
        }

        let mut lines = stdin().lines();
        loop {
            stdout().write_all(b"\n> ")?;
            stdout().flush()?;

            match lines.next().transpose()? {
                Some(line) => {
                    if self.handle_line(&client, &line)?.is_break() {
                        break Ok(());
                    }
                }
                None => break Ok(()),
            }
        }
    }

    fn handle_line(&self, search: &SearchClient, line: &str) -> anyhow::Result<ControlFlow<()>> {
        let line = line.trim();
        match line {
            "quit" | "q" | "" => return Ok(ControlFlow::Break(())),
            "reindex" => {
                let documents = ingest::run(self.release_version.clone())?;
                search.index(&self.index_name, &documents)?;
            }
            _ => {
                for result in search.query(&self.index_name, line, Some(4))? {
                    let content = result
                        .content()
                        .split('\n')
                        .map(|line| format!("   {line}"))
                        .collect::<Vec<_>>()
                        .join("\n");

                    println!("### {} [{}]", result.title(), result.url());
                    if content.len() > 200 {
                        println!("{}…\n", &content[..200]);
                    } else {
                        println!("{content}\n");
                    }
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}
