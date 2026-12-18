# re_media_type

Part of the [`rerun`](https://github.com/rerun-io/rerun) family of crates.

[![Latest version](https://img.shields.io/crates/v/re_media_type.svg)](https://crates.io/crates/re_media_type)
[![Documentation](https://docs.rs/re_media_type/badge.svg)](https://docs.rs/re_media_type)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

A minimal media type (MIME type), such as `video/mp4`.

`MediaType` is a newtype over the text of a media type.
It lets a function ask for a media type instead of for any string.
It has constants for the media types that Rerun uses.

## Why not `mime` or `mediatype`?
This crate only has to compare a media type with a known constant, test its top-level type, print it, and pass its text on to another library.
That takes a few dozen lines of code and no parser, so we prefer to own them.

[`mime`](https://crates.io/crates/mime) (0.3) and [`mediatype`](https://crates.io/crates/mediatype) (0.23) are both good at what they do, which is to parse and model a complete media type, with suffix and parameters.
They do not fit how Rerun uses media types:

* **Rerun keeps text that is not a valid media type.**
  Media types come from user data, and when Rerun does not understand one, it must be able to show it to the user as it was written.
  Both crates reject such text when they parse it.
* **`mime`** has complete constants (such as `IMAGE_PNG`) only for the media types that are common on the web.
  For example, it has the separate names `VIDEO` and `MP4`, but no `video/mp4`.
  A `Mime` cannot be built in a `const` context, so each missing type would need a parse at run time.
* **`mediatype`** has `const` constructors and many predefined names, but it has two types: a borrowed one with a lifetime parameter, and an owned one.
  Only the borrowed one can be a constant.
  We want a single type without a lifetime parameter, that works both as a constant and as a struct field.
