// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A view of a single text document, for use with [`rerun::archetypes::TextDocument`].
///
/// \example views/text_document title="Use a blueprint to show a text document." image="https://static.rerun.io/text_log/3e563282ec2aaabd925efb21ac6c903d8f3bc52d/1024w.png" alt="Text document view rendering a Markdown example with headings, a formatting table, checkbox lists, links, and an image"
#[rerun::rerun_type]
#[docs(keywords = "text, document, markdown")]
#[rerun(view_identifier = "TextDocument")]
pub struct TextDocumentView {
    /// Formatting options for the text document view.
    pub format_options: rerun::blueprint::archetypes::TextDocumentFormat,
}
