use std::fs::create_dir_all;
use std::path::{Path, PathBuf};
use std::process::Command;

use indicatif::MultiProgress;
use rayon::prelude::{IntoParallelIterator as _, ParallelIterator as _};

use super::{Channel, Example, Install, wait_for_output};

/// Run examples in the repository and collect their requested `.rrd` outputs.
#[derive(argh::FromArgs)]
#[argh(subcommand, name = "rrd")]
pub struct Rrd {
    #[argh(positional, description = "directory to output `rrd` files into")]
    output_dir: PathBuf,

    #[argh(option, description = "include only examples in this channel")]
    channel: Channel,

    #[argh(option, description = "run only these examples")]
    examples: Vec<String>,

    #[argh(switch, description = "install examples before running")]
    install: bool,
}

impl Rrd {
    pub fn run(self) -> anyhow::Result<()> {
        let Self {
            output_dir,
            channel,
            examples: example_names,
            install,
        } = self;

        create_dir_all(&output_dir)?;

        if install {
            Install {
                channel,
                examples: example_names.clone(),
            }
            .run()?;
        }

        let workspace_root = re_build_tools::cargo_metadata()?.workspace_root;
        let mut examples = if example_names.is_empty() {
            channel.examples(workspace_root)?
        } else {
            Channel::Nightly
                .examples(workspace_root)?
                .into_iter()
                .filter(|example| example_names.contains(&example.name))
                .collect()
        };
        examples.sort_by(|a, b| a.name.cmp(&b.name));

        let progress = MultiProgress::new();
        let results: Vec<_> = examples
            .into_par_iter()
            .map(|example| example.run_for_ci(&progress, &output_dir))
            .collect();

        let mut num_failed = 0;
        for result in results {
            match result {
                Ok(Some(rrd_path)) => {
                    if let Ok(metadata) = std::fs::metadata(&rrd_path) {
                        println!(
                            "Output: {} ({})",
                            rrd_path.display(),
                            re_format::format_bytes(metadata.len() as _)
                        );
                    } else {
                        eprintln!("Missing rrd at {}", rrd_path.display());
                        num_failed += 1;
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("{err}");
                    num_failed += 1;
                }
            }
        }
        if 0 < num_failed {
            anyhow::bail!("Failed to run {num_failed} example(s)");
        }

        Ok(())
    }
}

impl Example {
    fn ci_command(&self, rrd_path: &Path) -> Command {
        let mut cmd = Command::new("python3");
        cmd.arg("-m").arg(&self.name);
        if !self.skip_rrd {
            cmd.arg("--save").arg(rrd_path);
        }
        cmd.args(&self.script_args);
        cmd
    }

    fn run_for_ci(
        self,
        progress: &MultiProgress,
        output_dir: &Path,
    ) -> anyhow::Result<Option<PathBuf>> {
        let tempdir = tempfile::tempdir()?;

        let initial_rrd_path = tempdir.path().join(&self.name).with_extension("rrd");

        {
            let mut cmd = self.ci_command(&initial_rrd_path);

            // Configure flushing so that:
            // * the resulting file size is deterministic
            // * the file is chunked into small batches for better streaming
            cmd.env("RERUN_FLUSH_TICK_SECS", 1_000_000_000.to_string());
            cmd.env("RERUN_FLUSH_NUM_BYTES", (128 * 1024).to_string());

            if self.allow_warnings {
                cmd.env("PYTHONWARNINGS", "default");
            } else {
                // raise exception on warnings, e.g. when using a @deprecated function
                cmd.env("PYTHONWARNINGS", "error");
            }

            cmd.env("RERUN_PANIC_ON_WARN", "1"); // any logged warnings/errors should cause a failure
            cmd.env("RERUN_STRICT", "1"); // any misuse of the API should cause a failure

            wait_for_output(cmd, &self.name, progress)?;
        }

        if self.skip_rrd {
            return Ok(None);
        }

        // Now run optimization on the result:
        let final_rrd_path = output_dir.join(&self.name).with_extension("rrd");

        let mut cmd = Command::new("python3");
        cmd.arg("-m").arg("rerun");
        cmd.arg("rrd");
        cmd.arg("optimize");
        // Small chunks for better streaming:
        cmd.arg("--max-size").arg("128KiB");
        cmd.arg(&initial_rrd_path);
        cmd.arg("-o").arg(&final_rrd_path);

        wait_for_output(cmd, &format!("{} optimization", self.name), progress)?;

        Ok(Some(final_rrd_path))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::{Example, Path};
    use crate::build_examples::Language;

    #[test]
    fn ci_command_only_passes_save_for_recording_examples() -> anyhow::Result<()> {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let rrd_path = Path::new("example.rrd");
        let server = Example::load(&workspace_root, "server_tables", Language::Python)?
            .ok_or_else(|| anyhow::anyhow!("missing server_tables example"))?;
        let clock = Example::load(&workspace_root, "clock", Language::Python)?
            .ok_or_else(|| anyhow::anyhow!("missing clock example"))?;

        let server_cmd = server.ci_command(rrd_path);
        let clock_cmd = clock.ci_command(rrd_path);
        assert_eq!(
            server_cmd.get_args().collect::<Vec<_>>(),
            ["-m", "server_tables"].map(OsStr::new),
        );
        assert_eq!(
            clock_cmd.get_args().collect::<Vec<_>>(),
            ["-m", "clock", "--save", "example.rrd"].map(OsStr::new),
        );
        Ok(())
    }
}
