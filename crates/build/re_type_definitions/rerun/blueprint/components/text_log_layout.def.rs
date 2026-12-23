// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// How a text log view lays out its messages.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
#[rust(derive(Copy, Default, PartialEq, Eq, PartialOrd, Ord))]
#[rust(repr = "transparent")]
#[rerun(state = "unstable")]
pub enum TextLogLayout {
    /// One line per message, with a column for each property.
    #[default]
    Table = 1,

    /// Whole messages, with those logged at the same time grouped together.
    ///
    /// Suits transcripts: messages keep their color, values logged next to the text are shown
    /// after it, and debug messages are folded to one line.
    Messages = 2,
}
