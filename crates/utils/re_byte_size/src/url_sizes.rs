use crate::SizeBytes;

impl SizeBytes for url::Url {
    /// The length of the serialization, which a `Url` owns as a `String`.
    ///
    /// `Url` does not expose the capacity of that buffer, so this can undercount.
    #[inline]
    fn heap_size_bytes(&self) -> u64 {
        self.as_str().len() as u64
    }
}
