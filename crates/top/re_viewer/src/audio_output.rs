//! The viewer's shared audio output.

/// The one audio output of the viewer, owned by `AppCore`.
///
/// Empty when built without the `audio` feature.
#[derive(Default)]
pub struct AudioOutput {
    /// Opens the output device on first use.
    #[cfg(feature = "audio")]
    pub player: re_audio::AudioPlayer,
}

#[cfg(feature = "audio")]
impl re_viewer_context::AudioOutput for AudioOutput {
    fn request(&self, request: re_audio::StreamRequest) {
        self.player.request(request);
    }

    fn output_error(&self) -> Option<re_audio::OutputError> {
        self.player.device_status().and_then(Result::err)
    }
}

#[cfg(debug_assertions)]
impl AudioOutput {
    /// Stage a short generated tone for playback.
    pub fn play_test_sound(&self) {
        cfg_select! {
            feature = "audio" => {
                // Replaying the test sound restarts it rather than layering a second copy.
                const TEST_SOUND_ID: re_audio::StreamId = re_audio::StreamId(0);
                self.player.play_once(TEST_SOUND_ID, re_audio::test_sound());
            }
            _ => {
                let _ = self;
            }
        }
    }
}

impl AudioOutput {
    /// Returns `None` when built without audio support. Borrowing the output does not open the device.
    #[cfg_attr(feature = "audio", expect(clippy::unnecessary_wraps))]
    pub fn playback(&self) -> Option<&dyn re_viewer_context::AudioOutput> {
        cfg_select! {
            feature = "audio" => Some(self),
            _ => None,
        }
    }

    /// Commit audio requested by this pass, or discard it with the rest of the pass.
    pub fn finish_ui_pass(&self, will_discard: bool) {
        cfg_select! {
            feature = "audio" => {
                if will_discard {
                    self.player.discard_requests();
                } else {
                    self.player.commit_requests();
                }
            }
            _ => {
                let _ = (self, will_discard);
            }
        }
    }
}
