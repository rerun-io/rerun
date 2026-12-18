use js_sys::Uint8Array;
use wasm_bindgen::JsCast as _;

use re_media_type::MediaType;
use re_tuid::Tuid;

use super::web_image_queue;
use super::{
    AsyncDecoder, Chunk, Frame, FrameContent, FrameInfo, Result, webcodecs::string_from_js_value,
};
use crate::{ChromaSubsamplingModes, DecodeError, FrameResult, Sender, VideoDataDescription};

pub struct DecodeJob {
    chunk: Chunk,
    media_type: MediaType,
    output_sender: Sender<FrameResult>,
}

impl DecodeJob {
    pub async fn run(self) {
        let result = match decode_image_with_browser(&self.chunk, &self.media_type).await {
            Ok(frame) => Ok(frame),
            Err(_) => decode_image_on_cpu(self.chunk, &self.media_type),
        };
        self.output_sender.send(result).ok();
    }
}

pub struct WebImageDecoder {
    /// Groups this decoder's jobs for round-robin scheduling and cancellation on reset or drop.
    id: Tuid,
    image_media_type: MediaType,
    bit_depth: Option<u8>,
    chroma_subsampling: Option<ChromaSubsamplingModes>,
    output_sender: Sender<FrameResult>,
}

impl WebImageDecoder {
    pub fn try_new(
        video_descr: &VideoDataDescription,
        output_sender: Sender<FrameResult>,
    ) -> Option<Self> {
        Some(Self {
            id: Tuid::new(),
            image_media_type: video_descr.image_codec_mime_type()?.into(),
            bit_depth: video_descr
                .encoding_details
                .as_ref()
                .and_then(|details| details.bit_depth),
            chroma_subsampling: video_descr
                .encoding_details
                .as_ref()
                .and_then(|details| details.chroma_subsampling),
            output_sender,
        })
    }
}

impl AsyncDecoder for WebImageDecoder {
    fn submit_chunk(&mut self, chunk: Chunk) -> Result<()> {
        let output_sender = self.output_sender.clone();
        let media_type = self.image_media_type.clone();
        if should_decode_on_cpu(self.bit_depth, self.chroma_subsampling) {
            // Unlike `createImageBitmap` requests, CPU decodes cannot overlap on the main thread.
            // `spawn_local` defers the work, but limiting its duration would require a time budget.
            re_async::spawn_local(async move {
                output_sender
                    .send(decode_image_on_cpu(chunk, &media_type))
                    .ok();
            });
        } else {
            let job = DecodeJob {
                chunk,
                media_type,
                output_sender,
            };
            web_image_queue::enqueue(self.id, job);
        }
        Ok(())
    }

    fn reset(&mut self, descr: &VideoDataDescription) -> Result<()> {
        web_image_queue::cancel_pending(self.id);
        if let Some(encoding_details) = &descr.encoding_details {
            self.image_media_type = encoding_details.codec_string.as_str().into();
            self.bit_depth = encoding_details.bit_depth;
            self.chroma_subsampling = encoding_details.chroma_subsampling;
        }
        Ok(())
    }
}

impl Drop for WebImageDecoder {
    fn drop(&mut self) {
        web_image_queue::cancel_pending(self.id);
    }
}

fn frame_info(chunk: &Chunk) -> FrameInfo {
    FrameInfo {
        // Every image decodes on its own.
        is_sync: Some(true),
        ..chunk.frame_info()
    }
}

async fn decode_image_with_browser(chunk: &Chunk, media_type: &MediaType) -> Result<Frame> {
    // Create a Blob from the image data.
    let uint8_array = Uint8Array::from(chunk.data.as_slice());
    let parts = js_sys::Array::new();
    parts.push(&uint8_array);

    let options = web_sys::BlobPropertyBag::new();
    if !media_type.as_str().is_empty() {
        options.set_type(media_type.as_str());
    }

    let blob =
        web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).map_err(|err| {
            DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(format!(
                "Failed to create Blob: {}",
                string_from_js_value(&err)
            )))
        })?;

    // Decode the image using createImageBitmap.
    let window = web_sys::window().ok_or_else(|| {
        DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(
            "No global window object".to_owned(),
        ))
    })?;

    let promise = window.create_image_bitmap_with_blob(&blob).map_err(|err| {
        DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(format!(
            "createImageBitmap failed: {}",
            string_from_js_value(&err)
        )))
    })?;

    let bitmap_js = promise.await.map_err(|err| {
        DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(format!(
            "createImageBitmap rejected: {}",
            string_from_js_value(&err)
        )))
    })?;

    // relint: allow(map_err_dropped): `dyn_into` returns the unconverted value, not an error
    let bitmap: web_sys::ImageBitmap = bitmap_js.dyn_into().map_err(|_js_err| {
        DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(
            "createImageBitmap did not return an ImageBitmap".to_owned(),
        ))
    })?;

    // Create a VideoFrame from the ImageBitmap.
    // The timestamp is required by the VideoFrame constructor.
    let init = web_sys::VideoFrameInit::new();
    init.set_timestamp(0);
    let video_frame =
        web_sys::VideoFrame::new_with_image_bitmap_and_video_frame_init(&bitmap, &init);
    // The frame holds its own reference to the pixels. Release the bitmap even if construction failed.
    bitmap.close();
    let video_frame = video_frame.map_err(|err| {
        DecodeError::WebDecoder(super::webcodecs::WebError::Decoding(format!(
            "Failed to create VideoFrame from ImageBitmap: {}",
            string_from_js_value(&err)
        )))
    })?;

    Ok(Frame {
        content: FrameContent::WebVideoFrame(super::webcodecs::WebVideoFrame(video_frame)),
        info: frame_info(chunk),
    })
}

fn decode_image_on_cpu(chunk: Chunk, media_type: &MediaType) -> Result<Frame> {
    let image_format = image::ImageFormat::from_mime_type(media_type.as_str())
        .or_else(|| image::guess_format(chunk.data.as_slice()).ok())
        .ok_or(DecodeError::WaitingForCodecDetails)?;

    let info = frame_info(&chunk);

    let mut reader = image::ImageReader::new(std::io::Cursor::new(chunk.data));
    reader.set_format(image_format);

    let content = super::image_decoder::decode_to_decoded_frame_content(reader)?;

    Ok(Frame {
        content: FrameContent::Decoded(content),
        info,
    })
}

/// Web APIs can handle 16bit images, but will always give us RGBA8 data in return.
///
/// We need to preserve both single-channelness and 16-bitness, so we have to decode those on the CPU instead of using browser decoding.
/// Single channel is important because otherwise our color-map application doesn't work.
/// We could also work around this by just flagging the data as "actually grayscale", but that's a bit more hacky
/// and we have to deal with >8bit images anyways.
fn should_decode_on_cpu(
    bit_depth: Option<u8>,
    chroma_subsampling: Option<ChromaSubsamplingModes>,
) -> bool {
    // `None` means GOP detection couldn't determine the metadata yet, so take the conservative
    // path and keep the data intact.
    bit_depth.is_none_or(|bit_depth| bit_depth > 8)
        || chroma_subsampling.is_none_or(|chroma_subsampling| {
            chroma_subsampling == ChromaSubsamplingModes::Monochrome
        })
}
