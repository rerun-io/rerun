use std::borrow::Cow;

/// A [media type](https://www.iana.org/assignments/media-types/media-types.xhtml)
/// (formerly known as a MIME type), such as `video/mp4`.
///
/// The text is neither validated nor normalized: it can come from user data, and Rerun must be
/// able to show a media type that it does not understand as it was written.
/// Two media types are thus equal only if their text is the same, including letter case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaType(Cow<'static, str>);

// The constants must not be built with a `const fn`: the compiler assumes that the result of a
// function call needs to be dropped, and then rejects `MediaType::X.as_str()` in a `const`.
impl MediaType {
    /// Plain text: `text/plain`.
    pub const TEXT: Self = Self(Cow::Borrowed("text/plain"));

    /// Markdown: `text/markdown`.
    pub const MARKDOWN: Self = Self(Cow::Borrowed("text/markdown"));

    /// JPEG image: `image/jpeg`.
    pub const JPEG: Self = Self(Cow::Borrowed("image/jpeg"));

    /// PNG image: `image/png`.
    pub const PNG: Self = Self(Cow::Borrowed("image/png"));

    /// TIFF image: `image/tiff`.
    pub const TIFF: Self = Self(Cow::Borrowed("image/tiff"));

    /// `glTF` model: `model/gltf+json`.
    pub const GLTF: Self = Self(Cow::Borrowed("model/gltf+json"));

    /// Binary `glTF` model: `model/gltf-binary`.
    pub const GLB: Self = Self(Cow::Borrowed("model/gltf-binary"));

    /// Wavefront `.obj` model: `model/obj`.
    pub const OBJ: Self = Self(Cow::Borrowed("model/obj"));

    /// Stereolithography model, binary or ASCII: `model/stl`.
    pub const STL: Self = Self(Cow::Borrowed("model/stl"));

    /// COLLADA model: `model/vnd.collada+xml`.
    pub const DAE: Self = Self(Cow::Borrowed("model/vnd.collada+xml"));

    /// gRPC over HTTP/2, without a message format suffix such as `+proto`: `application/grpc`.
    pub const GRPC: Self = Self(Cow::Borrowed("application/grpc"));

    /// gRPC-Web, without a message format suffix such as `+proto`: `application/grpc-web`.
    pub const GRPC_WEB: Self = Self(Cow::Borrowed("application/grpc-web"));

    /// RVL compressed depth image: `application/rvl`.
    pub const RVL: Self = Self(Cow::Borrowed("application/rvl"));

    /// MP4 video: `video/mp4`.
    pub const MP4: Self = Self(Cow::Borrowed("video/mp4"));

    /// AAC audio in a raw ADTS stream: `audio/aac`.
    pub const AAC: Self = Self(Cow::Borrowed("audio/aac"));

    /// FLAC audio: `audio/flac`.
    pub const FLAC: Self = Self(Cow::Borrowed("audio/flac"));

    /// M4A audio (AAC in an MP4 container): `audio/mp4`.
    pub const M4A: Self = Self(Cow::Borrowed("audio/mp4"));

    /// MP3 audio: `audio/mpeg`.
    pub const MP3: Self = Self(Cow::Borrowed("audio/mpeg"));

    /// Ogg audio: `audio/ogg`.
    pub const OGG: Self = Self(Cow::Borrowed("audio/ogg"));

    /// WAV audio: `audio/wav`.
    pub const WAV: Self = Self(Cow::Borrowed("audio/wav"));

    /// Rerun recording: `application/x-rerun`. This is not a standardized media type.
    pub const RRD: Self = Self(Cow::Borrowed("application/x-rerun"));

    /// MCAP recording: `application/x-mcap`. This is not a standardized media type.
    pub const MCAP: Self = Self(Cow::Borrowed("application/x-mcap"));

    /// PLY (Polygon File Format) geometry: `application/x-ply`. This is not a standardized media type.
    pub const PLY: Self = Self(Cow::Borrowed("application/x-ply"));
}

impl MediaType {
    /// The text of the media type, e.g. `video/mp4`.
    #[inline]
    pub const fn as_str(&self) -> &str {
        match &self.0 {
            Cow::Borrowed(text) => text,
            Cow::Owned(text) => text.as_str(),
        }
    }

    /// Is the top-level type `video`?
    #[inline]
    pub fn is_video(&self) -> bool {
        self.0.starts_with("video/")
    }

    /// The file extension of an image, e.g. `png` for `image/png`.
    ///
    /// This is the subtype of an `image/…` media type, so `image/jpeg` gives `jpeg`.
    /// Returns `None` if the top-level type is not `image`.
    #[inline]
    pub fn image_extension(&self) -> Option<&str> {
        self.as_str().strip_prefix("image/")
    }
}

impl std::fmt::Display for MediaType {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl From<&str> for MediaType {
    #[inline]
    fn from(text: &str) -> Self {
        Self(Cow::Owned(text.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::MediaType;

    #[test]
    fn constant_equals_owned_text() {
        assert_eq!(MediaType::from("video/mp4"), MediaType::MP4);
        assert_ne!(MediaType::from("Video/MP4"), MediaType::MP4);
        assert_ne!(MediaType::from("video/mp4; codecs=avc1"), MediaType::MP4);
    }

    #[test]
    fn constant_text_in_const_context() {
        const MP4: &str = MediaType::MP4.as_str();
        assert_eq!(MP4, "video/mp4");
    }

    #[test]
    fn is_video() {
        assert!(MediaType::MP4.is_video());
        assert!(MediaType::from("video/x-unknown").is_video());
        for text in [
            "",
            "video",
            "videos/mp4",
            "Video/mp4",
            "audio/mp4",
            " video/mp4",
        ] {
            assert!(!MediaType::from(text).is_video(), "{text:?}");
        }
    }

    #[test]
    fn image_extension() {
        assert_eq!(MediaType::PNG.image_extension(), Some("png"));
        assert_eq!(MediaType::JPEG.image_extension(), Some("jpeg"));
        assert_eq!(MediaType::MP4.image_extension(), None);
        assert_eq!(MediaType::from("images/png").image_extension(), None);
    }

    #[test]
    fn invalid_text_is_kept() {
        let text = "not a media type";
        assert_eq!(MediaType::from(text).as_str(), text);
        assert_eq!(MediaType::from(text).to_string(), text);
    }
}
