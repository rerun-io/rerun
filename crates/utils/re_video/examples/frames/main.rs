//! Decodes an mp4 to a folder of images.

// The example needs a thread that can block on the decoder's output channel.
#[cfg(not(target_arch = "wasm32"))]
mod native;

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    native::run();
}
