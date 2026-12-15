//! Crate that combines several development utilities.
//!
//! To get an overview over all tools run `pixi run dev-tools --help`.

#![expect(clippy::print_stdout, clippy::print_stderr)] // Dev tool

use argh::FromArgs;
use url::Url;

mod build_examples;
mod build_search_index;

#[derive(FromArgs)]
#[argh(subcommand)]
enum Commands {
    BuildExamples(build_examples::Args),
    SearchIndex(build_search_index::Args),
}

/// Various development tools for Rerun.
#[derive(FromArgs)]
struct TopLevel {
    #[argh(subcommand)]
    cmd: Commands,
}

/// `base` with `segments` appended to its path: `https://host/a` and `["b", "c"]` make `https://host/a/b/c`.
///
/// Unlike [`Url::join`], this keeps the last path segment of `base`.
fn with_path_segments(base: &Url, segments: &[&str]) -> anyhow::Result<Url> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|()| anyhow::anyhow!("{base} cannot be a base URL"))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

fn main() -> anyhow::Result<()> {
    re_tls::install_default_crypto_provider();

    let args: TopLevel = argh::from_env();

    match args.cmd {
        Commands::BuildExamples(args) => build_examples::main(args),
        Commands::SearchIndex(args) => build_search_index::main(args),
    }
}

#[cfg(test)]
mod tests {
    use url::Url;

    #[test]
    fn with_path_segments() -> anyhow::Result<()> {
        for (base, expected) in [
            (
                "http://localhost:7700",
                "http://localhost:7700/indexes/a%20b",
            ),
            (
                "http://localhost:7700/",
                "http://localhost:7700/indexes/a%20b",
            ),
            ("https://host/prefix", "https://host/prefix/indexes/a%20b"),
            ("https://host/prefix/", "https://host/prefix/indexes/a%20b"),
        ] {
            let url = super::with_path_segments(&Url::parse(base)?, &["indexes", "a b"])?;
            assert_eq!(url.as_str(), expected, "{base}");
        }
        assert!(super::with_path_segments(&Url::parse("mailto:a@b.c")?, &["x"]).is_err());
        Ok(())
    }
}
