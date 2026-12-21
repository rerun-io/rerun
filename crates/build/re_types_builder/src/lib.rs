#![allow(clippy::iter_over_hash_type)]
#![expect(clippy::print_stdout, clippy::print_stderr)] // Build tool

//! This crate implements Rerun's code generation tools.
//!
//! These tools translate `re_type_definitions` — a subset of Rust — into code.
//!
//! They are invoked by `pixi run codegen`.
//!
//!
//! ### Organization
//!
//! The code generation process happens in 3 phases.
//!
//! #### 1. Parse the type definitions.
//!
//! The definitions live in `crates/build/re_type_definitions/` and are written in a subset of
//! Rust: enough for rustc to compile them (which is how they get name resolution, typo-checking,
//! rust-analyzer and `cargo fmt`) and no more. Parsing them yields higher level objects that are
//! much easier to inspect/manipulate and overall friendlier to work with.
//!
//! Look for `objects/from_rust.rs`.
//!
//! #### 2. Fill the Arrow registry.
//!
//! The Arrow registry keeps track of all type definitions and maps them to Arrow datatypes.
//!
//! Look for `type_registry.rs`.
//!
//! #### 3. Run the actual codegen pass for a given language.
//!
//! We currently have two different codegen passes implemented at the moment: Python & Rust.
//!
//! Codegen passes use the objects from phase one and the registry from phase two in order to
//! generate user-facing code for Rerun's SDKs.
//!
//! These passes are intentionally implemented using a very low-tech no-frills approach (stitch
//! strings together, make liberal use of `unimplemented`, etc) that keep them flexible in the
//! face of ever changing needs in the generated code.
//!
//! Look for `codegen/python.rs` and `codegen/rust.rs`.
//!
//!
//! ### Error handling
//!
//! Keep in mind: this is all _build-time_ code that will never see the light of runtime.
//! There is therefore no need for fancy error handling in this crate: all errors are fatal to the
//! build anyway.
//!
//! Make sure to crash as soon as possible when something goes wrong and to attach all the
//! appropriate/available context using `anyhow`'s `with_context` (e.g. always include the
//! fully-qualified name of the faulty type/field) and you're good to go.
//!
//!
//! ### Testing
//!
//! Same comment as with error handling: this code becomes irrelevant at runtime, and so testing it
//! brings very little value.
//!
//! Make sure to test the behavior of its output though: `re_sdk_types`!
//!
//!
//! ### Understanding the subtleties of affixes
//!
//! So-called "affixes" are effects applied to objects defined with the Rerun IDL and that affect
//! the way these objects behave and interoperate with each other (so, yes, monads. shhh.).
//!
//! There are 3 distinct and very common affixes used when working with Rerun's IDL: transparency,
//! nullability and plurality.
//!
//! Broadly, we can describe these affixes as follows:
//! - Transparency allows for bypassing a single layer of typing (e.g. to "extract" a field out of
//!   a struct).
//! - Nullability specifies whether a piece of data is allowed to be left unspecified at runtime.
//! - Plurality specifies whether a piece of data is actually a collection of that same type.
//!
//! We say "broadly" here because the way these affixes ultimately affect objects in practice will
//! actually depend on the kind of object that they are applied to, of which there are 3: archetypes,
//! components and encodings.
//!
//! Not only that, but objects defined in Rerun's IDL are materialized into 3 distinct environments:
//! IDL definitions, Arrow datatypes and native code (e.g. Rust & Python).
//!
//! These environment have vastly different characteristics, quirks, pitfalls and limitations,
//! which once again lead to these affixes having different, sometimes surprising behavior
//! depending on the environment we're interested in.
//! Also keep in mind that the definitions and native code are generally designed around arrays of
//! structures, while Arrow is all about structures of arrays!
//!
//! All in all, these interactions between affixes, object kinds and environments lead to a
//! combinatorial explosion of edge cases that can be very confusing when it comes to (de)serialization
//! code, and even API design.
//!
//! When in doubt, check out the `rerun.testing.archetypes.AffixFuzzer` IDL definitions, generated code and
//! test suites for definitive answers.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

// TODO(#2365): support for external IDL definitions

// ---

// TODO(#3408): remove unwrap()
#![expect(clippy::unwrap_used)]
// NOTE: This crate isn't only okay with `unimplemented`, it actively encourages it.
#![expect(clippy::unimplemented)]

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use re_build_tools::{
    ContentHash, compute_crate_hash, compute_dir_filtered_hash, compute_dir_hash,
};

use crate::format::NoopCodeFormatter;

mod attributes;
mod codegen;
mod format;
mod objects;
mod type_registry;

pub mod data_type;
mod docs;

pub mod report;

/// In-memory generated files.
///
/// Generated by the codegen pass, modified in-place by the post-processing passes (formatting
/// etc), and finally written to disk by the I/O pass.
pub type GeneratedFiles = std::collections::BTreeMap<camino::Utf8PathBuf, String>;

pub use self::attributes::{
    ATTR_DEFAULT, ArrowAttr, Attribute, CppAttr, DocsAttr, PythonAttr, RerunAttr, RustAttr,
};
pub use self::codegen::{
    CodeGenerator, CppCodeGenerator, DefinitionsCodeGenerator, DocsCodeGenerator,
    PythonCodeGenerator, RustCodeGenerator, SnippetsRefCodeGenerator, VIEW_GUIDES_DIR,
};
pub use self::data_type::AtomicDataType;
pub use self::docs::Docs;
pub use self::format::{CodeFormatter, CppCodeFormatter, PythonCodeFormatter, RustCodeFormatter};
pub use self::objects::{
    Attributes, EnumIntegerType, Object, ObjectClass, ObjectField, ObjectKind, Objects, Type,
};
pub use self::report::{Report, Reporter};
pub use self::type_registry::TypeRegistry;

// --- Entrypoints ---

use camino::{Utf8Path, Utf8PathBuf};

/// Handles the two language-agnostic passes of the codegen pipeline:
/// 1. Parse the type definitions.
/// 2. Compute the Arrow registry.
///
/// Panics on error.
///
/// - `definitions_dir`: path to the root directory of the definition tree.
pub fn generate_lang_agnostic(
    reporter: &Reporter,
    definitions_dir: impl AsRef<Utf8Path>,
) -> (Objects, TypeRegistry) {
    re_tracing::profile_function!();

    let objects = Objects::from_rust_definitions(reporter, definitions_dir);
    let type_registry = TypeRegistry::from_objects(&objects);

    (objects, type_registry)
}

/// Generates .gitattributes files that mark up all generated files as generated.
fn generate_gitattributes_for_generated_files(files_to_write: &mut GeneratedFiles) {
    let generated: Vec<_> = files_to_write.keys().cloned().collect();
    mark_as_generated(files_to_write, generated);
}

/// Adds a `.gitattributes` to every directory holding one of `generated`, marking those files
/// — and the `.gitattributes` itself — as `linguist-generated=true`.
///
/// Only the listed files are marked, so a directory can hold generated and hand-written files side
/// by side. It is one file per directory because that is the only name git reads.
pub(crate) fn mark_as_generated(
    files_to_write: &mut GeneratedFiles,
    generated: impl IntoIterator<Item = Utf8PathBuf>,
) {
    re_tracing::profile_function!();

    const FILENAME: &str = ".gitattributes";

    let mut filepaths_per_folder = BTreeMap::default();

    for filepath in generated {
        let Some(dirpath) = filepath.parent().map(Utf8Path::to_path_buf) else {
            continue;
        };
        let files: &mut Vec<_> = filepaths_per_folder.entry(dirpath).or_default();
        files.push(filepath);
    }

    for (dirpath, mut files) in filepaths_per_folder {
        let gitattributes_path = dirpath.join(FILENAME);
        files.sort(); // The order the files were generated in is not ours to rely on.

        let generated_files = std::iter::chain(
            std::iter::once(FILENAME.to_owned()), // The attributes itself is generated!
            files.iter().map(|filepath| {
                format_path(
                    filepath
                        .strip_prefix(&dirpath)
                        .with_context(|| {
                            format!("Failed to make {filepath} relative to {dirpath}.")
                        })
                        .unwrap(),
                )
            }),
        )
        .map(|s| format!("{s} linguist-generated=true"))
        .collect::<Vec<_>>();

        let content = format!(
            "# DO NOT EDIT! This file is generated by {}\n\n{}\n",
            format_path(file!()),
            generated_files.join("\n")
        );

        files_to_write.insert(gitattributes_path, content);
    }
}

/// This will automatically emit a `rerun-if-changed` clause for all the files that were hashed.
pub fn compute_re_types_builder_hash() -> ContentHash {
    re_tracing::profile_function!();

    compute_crate_hash("re_types_builder")
}

pub struct SourceLocations<'a> {
    pub definitions_dir: &'a Utf8Path,
    pub snippets_dir: &'a Utf8Path,
    pub python_output_dir: &'a Utf8Path,
    pub cpp_output_dir: &'a Utf8Path,

    /// Hand-written guides that the docs codegen inlines into the generated view pages.
    pub docs_view_guides_dir: &'a Utf8Path,
}

/// Also triggers a re-build if anything that affects the hash changes.
pub fn compute_re_types_hash(locations: &SourceLocations<'_>) -> ContentHash {
    re_tracing::profile_function!();

    // NOTE: We need to hash both the type definitions as well as the source code of the
    // code generator itself!
    let re_types_builder_hash = compute_re_types_builder_hash();
    let definitions_hash = compute_dir_hash(locations.definitions_dir, Some(&["rs"]));
    let snippets_hash = compute_dir_hash(locations.snippets_dir, Some(&["rs", "py", "cpp"]));
    let snippets_index_hash = locations.snippets_dir.parent().map(|dir| {
        compute_dir_filtered_hash(dir, |path| path.to_str().unwrap().ends_with("INDEX.md"))
    });
    let python_extensions_hash = compute_dir_filtered_hash(locations.python_output_dir, |path| {
        path.to_str().unwrap().ends_with("_ext.py")
    });
    let cpp_extensions_hash = compute_dir_filtered_hash(locations.cpp_output_dir, |path| {
        path.to_str().unwrap().ends_with("_ext.cpp")
    });
    let docs_view_guides_hash = compute_dir_hash(locations.docs_view_guides_dir, Some(&["md"]));

    let new_hash = ContentHash::combine(
        [
            Some(&re_types_builder_hash),
            Some(&definitions_hash),
            Some(&snippets_hash),
            snippets_index_hash.as_ref(),
            Some(&python_extensions_hash),
            Some(&cpp_extensions_hash),
            Some(&docs_view_guides_hash),
        ]
        .into_iter()
        .flatten(),
    );

    re_log::debug!("re_types_builder_hash: {re_types_builder_hash}");
    re_log::debug!("definitions_hash: {definitions_hash}");
    re_log::debug!("snippets_hash: {snippets_hash}");
    re_log::debug!("snippets_index_hash: {snippets_index_hash:?}");
    re_log::debug!("python_extensions_hash: {python_extensions_hash}");
    re_log::debug!("cpp_extensions_hash: {cpp_extensions_hash}");
    re_log::debug!("new_hash: {new_hash}");

    new_hash
}

/// Generates, formats and optionally writes code.
///
/// If `check` is true, this will run a comparison check instead of writing files to disk.
///
/// Panics on error.
fn generate_code(
    reporter: &Reporter,
    objects: &Objects,
    type_registry: &TypeRegistry,
    generator: &mut dyn CodeGenerator,
    formatter: &mut dyn CodeFormatter,
    orphan_paths_opt_out: &BTreeSet<Utf8PathBuf>,
    check: bool,
) {
    use rayon::prelude::*;

    // Generate in-memory code files:
    let mut files = generator.generate(reporter, objects, type_registry);

    for (filepath, contents) in &files {
        if !contents.contains("DO NOT EDIT") {
            reporter.error_file(
                filepath,
                "Generated file missing DO NOT EDIT warning. Use the `autogen_warning!` macro.",
            );
        }
    }

    // Generate in-memory gitattribute files:
    generate_gitattributes_for_generated_files(&mut files);

    // Format in-memory files:
    formatter.format(reporter, &mut files);

    if check {
        files.par_iter().for_each(|(filepath, contents)| {
            let cur_contents = std::fs::read_to_string(filepath).unwrap();
            if *contents != cur_contents {
                reporter.error(filepath.as_str(), "", "out of sync");
            }
        });
        return;
    }

    // Write all files to filesystem:
    {
        re_tracing::profile_wait!("write_files");

        files.par_iter().for_each(|(filepath, contents)| {
            crate::codegen::common::write_file(filepath, contents);
        });
    }

    // Remove orphaned files:
    for path in orphan_paths_opt_out {
        files.retain(|filepath, _| filepath.parent() != Some(path));
        // If paths are specific files make sure we don't try to delete them
        if path.is_file() {
            files.insert(path.clone(), String::default());
        }
    }
    crate::codegen::common::remove_orphaned_files(reporter, &files);
}

/// Generates C++ code.
///
/// If `check` is true, this will run a comparison check instead of writing files to disk.
///
/// Panics on error.
///
/// - `output_path`: path to the root of the output.
pub fn generate_cpp_code(
    reporter: &Reporter,
    output_path: impl AsRef<Utf8Path>,
    objects: &Objects,
    type_registry: &TypeRegistry,
    check: bool,
) {
    re_tracing::profile_function!();

    let mut generator = CppCodeGenerator::new(output_path.as_ref());
    let mut formatter = CppCodeFormatter;

    // NOTE: In rerun_cpp we have a directory where we share generated code with handwritten code.
    // Make sure to filter out that directory, or else we will end up removing those handwritten
    // files.
    let orphan_path_opt_out = output_path.as_ref().join("src/rerun");

    generate_code(
        reporter,
        objects,
        type_registry,
        &mut generator,
        &mut formatter,
        &std::iter::once(orphan_path_opt_out).collect(),
        check,
    );
}

/// Generates Rust code.
///
/// If `check` is true, this will run a comparison check instead of writing files to disk.
///
/// Panics on error.
pub fn generate_rust_code(
    reporter: &Reporter,
    workspace_path: impl Into<Utf8PathBuf>,
    objects: &Objects,
    type_registry: &TypeRegistry,
    check: bool,
) {
    re_tracing::profile_function!();

    let mut generator = RustCodeGenerator::new(workspace_path);
    let mut formatter = RustCodeFormatter;

    generate_code(
        reporter,
        objects,
        type_registry,
        &mut generator,
        &mut formatter,
        &Default::default(),
        check,
    );
}

/// Generates Python code.
///
/// If `check` is true, this will run a comparison check instead of writing files to disk.
///
/// Panics on error.
///
/// - `output_pkg_path`: path to the root of the output package.
pub fn generate_python_code(
    reporter: &Reporter,
    output_pkg_path: impl AsRef<Utf8Path>,
    testing_output_pkg_path: impl AsRef<Utf8Path>,
    objects: &Objects,
    type_registry: &TypeRegistry,
    check: bool,
) {
    re_tracing::profile_function!();

    let mut generator =
        PythonCodeGenerator::new(output_pkg_path.as_ref(), testing_output_pkg_path.as_ref());
    let mut formatter =
        PythonCodeFormatter::new(output_pkg_path.as_ref(), testing_output_pkg_path.as_ref());

    // NOTE: In rerun_py we have a directory where we share generated code with handwritten code.
    // Make sure to filter out that directory, or else we will end up removing those handwritten
    // files.
    let orphan_path_opt_out = output_pkg_path
        .as_ref()
        .join("blueprint")
        .join("visualizers");

    generate_code(
        reporter,
        objects,
        type_registry,
        &mut generator,
        &mut formatter,
        &std::iter::once(orphan_path_opt_out).collect(),
        check,
    );
}

pub fn generate_docs(
    reporter: &Reporter,
    output_docs_dir: impl AsRef<Utf8Path>,
    objects: &Objects,
    type_registry: &TypeRegistry,
    check: bool,
) {
    re_tracing::profile_function!();

    re_log::info!("Generating docs to {}", output_docs_dir.as_ref());

    let mut generator = DocsCodeGenerator::new(output_docs_dir.as_ref());
    let mut formatter = NoopCodeFormatter;
    // We removed these components but left redirects to the replacements
    let orphan_path_opt_out = BTreeSet::from([
        output_docs_dir
            .as_ref()
            .join("components/pose_rotation_axis_angle.md"),
        output_docs_dir
            .as_ref()
            .join("components/pose_rotation_quat.md"),
        output_docs_dir
            .as_ref()
            .join("components/pose_translation3d.md"),
    ]);

    generate_code(
        reporter,
        objects,
        type_registry,
        &mut generator,
        &mut formatter,
        &orphan_path_opt_out,
        check,
    );
}

pub fn generate_snippets_ref(
    reporter: &Reporter,
    output_snippets_ref_dir: impl AsRef<Utf8Path>,
    objects: &Objects,
    type_registry: &TypeRegistry,
    check: bool,
) {
    re_tracing::profile_function!();

    re_log::info!(
        "Generating snippets_ref to {}",
        output_snippets_ref_dir.as_ref()
    );

    let mut generator = SnippetsRefCodeGenerator::new(output_snippets_ref_dir.as_ref());
    let mut formatter = NoopCodeFormatter;

    // NOTE: We generate in an existing folder, don't touch anything else.
    let orphan_path_opt_out = output_snippets_ref_dir.as_ref().to_owned();

    generate_code(
        reporter,
        objects,
        type_registry,
        &mut generator,
        &mut formatter,
        &std::iter::once(orphan_path_opt_out).collect(),
        check,
    );
}

/// Generates the module tree that makes the type definitions a real Rust crate.
///
/// The definitions themselves are hand-written and are the *input* to everything above; all this
/// writes is the `mod`/`pub use` scaffolding that declares them, so that adding a definition is
/// just adding a file. See `codegen/definitions/`.
///
/// If `check` is true, this compares against what is on disk instead of writing.
pub fn generate_definitions_module_tree(
    reporter: &Reporter,
    definition_dir: impl AsRef<Utf8Path>,
    objects: &Objects,
    check: bool,
) {
    re_tracing::profile_function!();

    use rayon::prelude::*;

    let definition_dir = definition_dir.as_ref();

    let mut generator = DefinitionsCodeGenerator::new(definition_dir);
    let mut files = generator.generate(reporter, objects, &TypeRegistry::default());
    RustCodeFormatter.format(reporter, &mut files);

    if check {
        files.par_iter().for_each(
            |(filepath, contents)| match std::fs::read_to_string(filepath) {
                Ok(on_disk) if on_disk == *contents => {}
                _ => reporter.error(filepath.as_str(), "", "out of sync"),
            },
        );
        return;
    }

    files.par_iter().for_each(|(filepath, contents)| {
        crate::codegen::common::write_file(filepath, contents);
    });

    remove_orphaned_module_files(reporter, definition_dir, &files);
}

/// The definitions live in the same tree as the module files we generate, and they are not ours to
/// delete — so a file only counts as orphaned if it is one we wrote in an earlier run.
fn remove_orphaned_module_files(
    reporter: &Reporter,
    definition_dir: &Utf8Path,
    files: &GeneratedFiles,
) {
    let walk = walkdir::WalkDir::new(definition_dir)
        .into_iter()
        .filter_map(Result::ok);

    for entry in walk {
        let Ok(filepath) = Utf8PathBuf::try_from(entry.path().to_path_buf()) else {
            continue;
        };

        if files.contains_key(&filepath) || filepath.extension() != Some("rs") {
            continue;
        }

        match std::fs::read_to_string(&filepath) {
            Ok(contents) if contents.contains("DO NOT EDIT") => {}
            _ => continue,
        }

        re_log::info!("Removing {filepath:?}");
        if let Err(err) = std::fs::remove_file(&filepath) {
            reporter.error_file(&filepath, err);
        }
    }
}

pub(crate) fn rerun_workspace_path() -> camino::Utf8PathBuf {
    let workspace_root = if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let manifest_dir = camino::Utf8PathBuf::from(manifest_dir)
            .canonicalize_utf8()
            .unwrap();
        manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf()
    } else {
        let file_path = camino::Utf8PathBuf::from(file!())
            .canonicalize_utf8()
            .unwrap();
        file_path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf()
    };

    assert!(
        workspace_root.exists(),
        "Failed to find workspace root, expected it at {workspace_root:?}"
    );

    // Check for something that only exists in root:
    assert!(
        workspace_root.join("CODE_OF_CONDUCT.md").exists(),
        "Failed to find workspace root, expected it at {workspace_root:?}"
    );

    workspace_root.canonicalize_utf8().unwrap()
}

/// Format the path with forward slashes, even on Windows.
pub(crate) fn format_path(path: impl AsRef<Utf8Path>) -> String {
    path.as_ref().as_str().replace('\\', "/")
}
