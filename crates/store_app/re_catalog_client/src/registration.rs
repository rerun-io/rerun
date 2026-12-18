//! Catalog registration workflows and task lifecycle.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use re_log_types::{EntryId, EntryName};
use re_protos::cloud::v1alpha1::ext::{DataSource, RegisterWithDatasetTaskDescriptor};
use re_protos::common::v1alpha1::TaskId;
use re_protos::common::v1alpha1::ext::{IfDuplicateBehavior, SegmentId};
use re_protos::protocol_level::ProtocolLevel;

use re_redap_client::{
    ApiError, ApiErrorKind, ApiResponseStream, ApiResult, ConnectionHandle, TaskCompletion,
    TaskStatus, TraceId, format_trace_ids,
};
use re_types_core::LayerName;

use crate::CatalogClient;

/// The outcome of one completed segment registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentRegistrationResult {
    pub recording_uri: url::Url,
    pub segment_id: SegmentId,
    pub error_msg: Option<String>,
}

/// A segment result paired with its position in the original descriptor list.
///
/// Completions arrive in task-completion order, and one pooled task may cover several descriptors.
/// [`RegistrationHandle::wait`] uses the index to restore descriptor order, while
/// [`RegistrationHandle::stream_results`] discards it to preserve completion order.
#[derive(Debug)]
struct IndexedRegistrationResult {
    descriptor_index: usize,
    result: SegmentRegistrationResult,
}

#[derive(Debug)]
struct Registration {
    request_trace_id: Option<TraceId>,
    task_descriptors: Box<[RegisterWithDatasetTaskDescriptor]>,

    /// Unique task IDs, in submission order (the server may pool several descriptors into one task).
    task_ids: Vec<TaskId>,
    descriptor_indices_by_task_id: HashMap<TaskId, Vec<usize>>,
}

/// Whether waiting failed before or after registration reached a terminal state.
#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    /// Registration failed terminally; waiting again will return the same error.
    #[error(transparent)]
    Failed(ApiError),

    /// The completion query failed; waiting again may succeed.
    #[error(transparent)]
    Query(ApiError),
}

impl From<RegistrationError> for ApiError {
    fn from(err: RegistrationError) -> Self {
        match err {
            RegistrationError::Failed(err) | RegistrationError::Query(err) => err,
        }
    }
}

/// A submitted dataset registration.
///
/// This retains the originating [`ConnectionHandle`], so lifecycle operations always resolve
/// through the registry and origin that submitted the registration.
/// Registration happens asynchronously on the server.
/// Dropping the handle does not cancel server work.
#[must_use = "registration continues asynchronously; wait for, stream, or cancel it"]
#[derive(Clone, Debug)]
pub struct RegistrationHandle {
    connection: ConnectionHandle,
    inner: Arc<Registration>,
}

impl RegistrationHandle {
    pub(crate) fn new(
        connection: ConnectionHandle,
        request_trace_id: Option<TraceId>,
        task_descriptors: Vec<RegisterWithDatasetTaskDescriptor>,
    ) -> Self {
        re_tracing::profile_function!();

        let mut task_ids = Vec::new();
        let mut descriptor_indices_by_task_id: HashMap<TaskId, Vec<usize>> = HashMap::new();
        for (index, descriptor) in task_descriptors.iter().enumerate() {
            descriptor_indices_by_task_id
                .entry(descriptor.task_id.clone())
                .or_insert_with(|| {
                    task_ids.push(descriptor.task_id.clone());
                    Vec::new()
                })
                .push(index);
        }

        Self {
            connection,
            inner: Arc::new(Registration {
                request_trace_id,
                task_descriptors: task_descriptors.into(),
                task_ids,
                descriptor_indices_by_task_id,
            }),
        }
    }

    /// Trace ID of the request that submitted the registration tasks.
    pub fn trace_id(&self) -> Option<TraceId> {
        self.inner.request_trace_id
    }

    /// Descriptors returned by the registration request, in submission order.
    pub fn descriptors(&self) -> &[RegisterWithDatasetTaskDescriptor] {
        &self.inner.task_descriptors
    }

    fn task_ids(&self) -> Vec<TaskId> {
        self.inner.task_ids.clone()
    }

    async fn indexed_results(
        &self,
        timeout: Duration,
    ) -> ApiResult<ApiResponseStream<IndexedRegistrationResult>> {
        if self.descriptors().is_empty() {
            // No tasks were run, so we also don't need a trace id.
            return Ok(ApiResponseStream::new(
                self.connection.origin().clone(),
                tokio_stream::empty(),
                None,
            ));
        }

        let completions = self
            .connection
            .client()
            .await?
            .task_completions(self.task_ids(), timeout)
            .await?;
        Ok(self.indexed(completions))
    }

    /// Pair each completion with the descriptors of the segments its task registered.
    fn indexed(
        &self,
        completions: ApiResponseStream<TaskCompletion>,
    ) -> ApiResponseStream<IndexedRegistrationResult> {
        let query_trace_id = completions.trace_id();
        let origin = self.connection.origin().clone();
        let registration = self.inner.clone();
        let stream = completions.flat_map(move |completion| {
            let results = completion_results(&origin, &registration, completion)
                .into_iter()
                .map(move |result| result.map_err(|err| err.with_trace_id(query_trace_id)));
            tokio_stream::iter(results)
        });

        ApiResponseStream::new(self.connection.origin().clone(), stream, query_trace_id)
    }

    /// Stream segment registration results as their tasks complete.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn stream_results(
        &self,
        timeout: Duration,
    ) -> ApiResult<ApiResponseStream<SegmentRegistrationResult>> {
        let results = self.indexed_results(timeout).await?;
        let query_trace_id = results.trace_id();
        Ok(ApiResponseStream::new(
            self.connection.origin().clone(),
            results.map(|result| result.map(|result| result.result)),
            query_trace_id,
        ))
    }

    /// Cancel all registration tasks.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn cancel(&self) -> ApiResult {
        if self.descriptors().is_empty() {
            return Ok(());
        }

        self.connection
            .client()
            .await?
            .cancel_tasks(self.task_ids())
            .await
    }

    /// Wait for all registration tasks to complete.
    ///
    /// Returns the registered segment IDs in descriptor order.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn wait(&self, timeout: Duration) -> Result<Vec<SegmentId>, RegistrationError> {
        if self.descriptors().is_empty() {
            return Ok(Vec::new());
        }

        let (completions, query_trace_id) = self
            .connection
            .client()
            .await
            .map_err(RegistrationError::Query)?
            .task_outcomes(self.task_ids(), timeout)
            .await
            .map_err(RegistrationError::Query)?;
        let completions = ApiResponseStream::new(
            self.connection.origin().clone(),
            tokio_stream::iter(completions.into_iter().map(Ok)),
            query_trace_id,
        );
        self.collect_results(self.indexed(completions)).await
    }

    async fn collect_results(
        &self,
        mut results: ApiResponseStream<IndexedRegistrationResult>,
    ) -> Result<Vec<SegmentId>, RegistrationError> {
        let query_trace_id = results.trace_id();
        let mut outcomes = vec![None; self.descriptors().len()];
        while let Some(result) = results.next().await {
            let result = result.map_err(RegistrationError::Query)?;
            let previous = outcomes[result.descriptor_index].replace(result.result);
            re_log::debug_assert!(
                previous.is_none(),
                "task-completion stream returned descriptor {} more than once",
                result.descriptor_index
            );
        }

        // A cleanly exhausted completion stream reports each requested task exactly once.
        re_log::debug_assert!(
            outcomes.iter().all(Option::is_some),
            "task-completion stream ended before every requested task reached a terminal state"
        );

        let mut segment_ids = Vec::with_capacity(outcomes.len());
        let mut seen_errors = HashSet::new();
        let mut errors = Vec::new();
        for (descriptor, outcome) in std::iter::zip(self.descriptors(), outcomes) {
            let error = match outcome {
                Some(result) if result.error_msg.is_none() => {
                    segment_ids.push(result.segment_id);
                    continue;
                }
                Some(result) => result.error_msg,
                None => Some(format!(
                    "registration task '{}' completed without a result",
                    descriptor.task_id.id
                )),
            };
            if let Some(error) = error
                && seen_errors.insert(error.clone())
            {
                errors.push(error);
            }
        }

        if errors.is_empty() {
            return Ok(segment_ids);
        }

        Err(RegistrationError::Failed(ApiError::invalid_arguments(
            self.connection.origin(),
            format!(
                "Registration failed.{}\n\nThe following segments failed:\n{}",
                format_trace_ids(self.trace_id(), query_trace_id),
                errors.join("\n")
            ),
        )))
    }
}

fn completion_results(
    origin: &re_uri::Origin,
    registration: &Registration,
    completion: ApiResult<TaskCompletion>,
) -> Vec<ApiResult<IndexedRegistrationResult>> {
    re_tracing::profile_function!();

    let TaskCompletion {
        task_id,
        status,
        message,
    } = match completion {
        Ok(completion) => completion,
        Err(err) => return vec![Err(err)],
    };
    let Some(indices) = registration.descriptor_indices_by_task_id.get(&task_id) else {
        return vec![Err(ApiError::with_kind_and_source(
            origin,
            ApiErrorKind::InvalidServer,
            None,
            std::io::Error::other("server returned an unrequested registration task"),
            format!(
                "task-completion query returned unrequested task ID '{}'",
                task_id.id
            ),
        ))];
    };
    let error = registration_error(&task_id, &status, message.as_deref());
    indices
        .iter()
        .map(|&descriptor_index| {
            let descriptor = &registration.task_descriptors[descriptor_index];
            Ok(IndexedRegistrationResult {
                descriptor_index,
                result: SegmentRegistrationResult {
                    recording_uri: descriptor.storage_url.clone(),
                    segment_id: descriptor.segment_id.clone(),
                    error_msg: error.clone(),
                },
            })
        })
        .collect()
}

fn registration_error(
    task_id: &TaskId,
    status: &TaskStatus,
    message: Option<&str>,
) -> Option<String> {
    match status {
        TaskStatus::Success => None,
        TaskStatus::Cancelled => Some("registration was cancelled".to_owned()),
        TaskStatus::Other(_) => message
            .filter(|message| !message.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                Some(format!(
                    "registration task '{}' finished with status '{status}'",
                    task_id.id
                ))
            }),
    }
}

/// Fails unless the server registers a data source under its `segment_id`.
///
/// A server without this capability ignores the field and registers the source under its
/// recording id, so the check must run before submitting.
pub fn check_segment_id_override(connection: &re_redap_client::Connection) -> ApiResult<()> {
    if connection
        .capabilities()
        .has(re_protos::capabilities::CATALOG_WRITE_SEGMENT_ID_OVERRIDE)
    {
        Ok(())
    } else {
        Err(ApiError::unimplemented(
            connection.origin(),
            "this server does not support setting the segment id of a registered recording; \
             it requires Rerun 0.44 or Rerun DB 0.21 or later",
        ))
    }
}

/// Fails unless the server registers the store a data source names in its `store_id`.
///
/// A server that predates the field ignores it and picks the store itself, so the check must run
/// before submitting.
pub fn check_server_level_for_store_id(connection: &re_redap_client::Connection) -> ApiResult<()> {
    if connection.server_protocol_level() >= ProtocolLevel::REGISTER_STORE_ID {
        Ok(())
    } else {
        Err(ApiError::unimplemented(
            connection.origin(),
            "this server does not support choosing which store of a file to register; \
             it requires Rerun 0.45 or Rerun DB 0.21 or later",
        ))
    }
}

impl CatalogClient {
    /// Unregisters segments and layers from the dataset.
    ///
    /// This is an asynchronous operation, and returns a list of task ids.
    ///
    /// This method acts as a *product* filter:
    /// * empty `segments_to_drop` + empty `layers_to_drop`: invalid argument error
    /// * empty `segments_to_drop` + non-empty `layers_to_drop`: remove specified layers for *all* segments
    /// * non-empty `segments_to_drop` + empty `layers_to_drop`: remove *all* layers for specified segments
    /// * non-empty `segments_to_drop` + non-empty `layers_to_drop`: delete *all* specified layers for *all* specified segments
    ///
    /// If `force`, deletion will go through regardless of the segments/layers' current statuses.
    /// This is only useful in the very specific, catastrophic scenario where the contents of the
    /// task queue were lost and some tasks are now stuck in `status=pending` forever.
    /// Do not use this unless you know exactly what you're doing.
    pub async fn unregister_from_dataset(
        &self,
        dataset_id: EntryId,
        segments_to_drop: Vec<SegmentId>,
        layers_to_drop: Vec<LayerName>,
        force: bool,
    ) -> ApiResult<(Option<TraceId>, Vec<TaskId>)> {
        self.client()
            .await?
            .unregister_from_dataset(dataset_id, segments_to_drop, layers_to_drop, force)
            .await
    }

    /// Initiate asynchronous registration of the provided data sources with a dataset.
    ///
    /// # Server requirements
    ///
    /// Checked before anything is submitted:
    /// * [`DataSource::segment_id_override`] needs the capability
    ///   [`re_protos::capabilities::CATALOG_WRITE_SEGMENT_ID_OVERRIDE`].
    /// * [`DataSource::store_id`] needs protocol level [`ProtocolLevel::REGISTER_STORE_ID`].
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn register_with_dataset(
        &self,
        dataset_id: EntryId,
        data_sources: Vec<DataSource>,
        on_duplicate: IfDuplicateBehavior,
    ) -> ApiResult<RegistrationHandle> {
        let mut connection = self.connection().connection().await?;

        if data_sources
            .iter()
            .any(|ds| ds.segment_id_override.is_some())
        {
            check_segment_id_override(&connection)?;
        }
        if data_sources.iter().any(|ds| ds.store_id.is_some()) {
            check_server_level_for_store_id(&connection)?;
        }

        let (trace_id, descriptors) = connection
            .client
            .register_with_dataset(dataset_id, data_sources, on_duplicate)
            .await?;

        Ok(RegistrationHandle::new(
            self.connection().clone(),
            trace_id,
            descriptors,
        ))
    }

    /// Ensure a dataset exists and register `data_sources` with it.
    ///
    /// `timeout` applies to the task-completion query.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn ensure_dataset_and_register(
        &self,
        dataset_name: &EntryName,
        data_sources: Vec<DataSource>,
        on_duplicate: IfDuplicateBehavior,
        timeout: std::time::Duration,
    ) -> ApiResult<(EntryId, SegmentId)> {
        let dataset_id = self.find_or_create_dataset(dataset_name).await?;
        let registration = self
            .register_with_dataset(dataset_id, data_sources, on_duplicate)
            .await?;
        let segment_id = registration
            .wait(timeout)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| {
                ApiError::invalid_arguments(
                    self.origin(),
                    "server registered the file but returned no segments",
                )
            })?;

        Ok((dataset_id, segment_id))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use re_protos::cloud::v1alpha1::ext::DataSourceKind;

    use super::*;
    use re_redap_client::ConnectionRegistry;

    fn descriptor(task_id: &str, segment_id: &str) -> RegisterWithDatasetTaskDescriptor {
        RegisterWithDatasetTaskDescriptor {
            layer_name: LayerName::base(),
            segment_id: SegmentId::from(segment_id),
            segment_type: DataSourceKind::Rrd,
            storage_url: url::Url::parse(&format!("file:///{segment_id}.rrd"))
                .expect("test URL is valid"),
            task_id: TaskId {
                id: task_id.to_owned(),
            },
        }
    }

    fn connection_handle() -> ConnectionHandle {
        ConnectionHandle::new(
            ConnectionRegistry::new_without_stored_credentials(),
            re_uri::Origin::http_local_host(1),
        )
    }

    fn handle() -> RegistrationHandle {
        RegistrationHandle::new(
            connection_handle(),
            None,
            vec![
                descriptor("A", "segment-0"),
                descriptor("B", "segment-1"),
                descriptor("A", "segment-2"),
            ],
        )
    }

    fn completion(task_id: &str, status: &str, message: Option<&str>) -> TaskCompletion {
        TaskCompletion {
            task_id: TaskId {
                id: task_id.to_owned(),
            },
            status: TaskStatus::parse(status),
            message: message.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn indexes_pooled_tasks_in_descriptor_order() {
        let handle = handle();
        assert_eq!(
            handle.task_ids(),
            vec![TaskId { id: "A".into() }, TaskId { id: "B".into() }]
        );
        assert_eq!(
            handle.inner.descriptor_indices_by_task_id[&TaskId { id: "A".into() }],
            [0, 2]
        );

        let results = completion_results(
            &re_uri::Origin::test(),
            &handle.inner,
            Ok(completion("A", "success", None)),
        );
        let indices = results
            .into_iter()
            .map(|result| result.expect("completion is valid").descriptor_index)
            .collect::<Vec<_>>();
        assert_eq!(indices, [0, 2]);
    }

    #[tokio::test]
    async fn wait_preserves_descriptor_order() {
        let handle = handle();
        let results = [
            completion_results(
                &re_uri::Origin::test(),
                &handle.inner,
                Ok(completion("B", "success", None)),
            ),
            completion_results(
                &re_uri::Origin::test(),
                &handle.inner,
                Ok(completion("A", "success", None)),
            ),
        ]
        .into_iter()
        .flatten();
        let stream =
            ApiResponseStream::new(re_uri::Origin::test(), tokio_stream::iter(results), None);

        assert_eq!(
            handle
                .collect_results(stream)
                .await
                .expect("all tasks completed successfully"),
            [
                SegmentId::from("segment-0"),
                SegmentId::from("segment-1"),
                SegmentId::from("segment-2")
            ]
        );
    }

    #[test]
    fn converts_registration_statuses() {
        let task_id = TaskId { id: "A".into() };
        assert_eq!(
            registration_error(&task_id, &TaskStatus::parse("success"), None),
            None
        );
        assert_eq!(
            registration_error(&task_id, &TaskStatus::parse("cancelled"), None).as_deref(),
            Some("registration was cancelled")
        );
        assert_eq!(
            registration_error(
                &task_id,
                &TaskStatus::parse("failed"),
                Some("specific failure")
            )
            .as_deref(),
            Some("specific failure")
        );
        assert_eq!(
            registration_error(&task_id, &TaskStatus::parse("not found"), None).as_deref(),
            Some("registration task 'A' finished with status 'not found'")
        );
        assert_eq!(
            registration_error(&task_id, &TaskStatus::parse("not found"), Some("")).as_deref(),
            Some("registration task 'A' finished with status 'not found'")
        );
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    #[should_panic(
        expected = "task-completion stream ended before every requested task reached a terminal state"
    )]
    async fn debug_asserts_missing_completion() {
        handle()
            .collect_results(ApiResponseStream::new(
                re_uri::Origin::test(),
                tokio_stream::empty(),
                None,
            ))
            .await
            .expect("a cleanly exhausted stream succeeds");
    }

    #[test]
    fn rejects_unrequested_task_completion() {
        let handle = handle();
        let err = completion_results(
            &re_uri::Origin::test(),
            &handle.inner,
            Ok(completion("unknown", "success", None)),
        )
        .pop()
        .expect("completion produces a result")
        .expect_err("unrequested task must fail");
        assert!(err.message.contains("unrequested task ID 'unknown'"));
    }

    #[tokio::test]
    async fn empty_lifecycle_does_not_connect() {
        let handle = RegistrationHandle::new(connection_handle(), None, Vec::new());

        assert!(
            handle
                .wait(Duration::ZERO)
                .await
                .expect("empty wait succeeds")
                .is_empty()
        );
        assert!(
            handle
                .stream_results(Duration::ZERO)
                .await
                .expect("empty stream succeeds")
                .next()
                .await
                .is_none()
        );
        handle.cancel().await.expect("empty cancellation succeeds");
    }
}
