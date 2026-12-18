//! A minimal media type (MIME type), such as `video/mp4`.
//!
//! [`MediaType`] is a newtype over the text of a media type.
//! It lets a function ask for a media type instead of for any string.
//! It has constants for the media types that Rerun uses.

mod media_type;

pub use self::media_type::MediaType;
