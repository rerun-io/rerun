use std::ops::ControlFlow;

use anyhow::Context as _;
use url::Url;

use super::ingest::Document;

const DEFAULT_URL: &str = "http://localhost:7700";

/// The master key of a Meilisearch instance, which grants read and write access.
///
/// `Debug` does not show the key.
#[derive(Clone)]
pub struct MasterKey(String);

static_assertions::assert_not_impl_any!(MasterKey: std::fmt::Display);

impl MasterKey {
    /// The value of the `Authorization` header of a request that uses this key.
    fn authorization_header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MasterKey").field(&"…").finish()
    }
}

impl Default for MasterKey {
    fn default() -> Self {
        Self(super::DEFAULT_KEY.to_owned())
    }
}

impl std::str::FromStr for MasterKey {
    type Err = std::convert::Infallible;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        Ok(Self(key.to_owned()))
    }
}

/// Connect to the Meilisearch instance at `url`, or to a local one if there is no `url`.
pub fn connect(url: Option<Url>, master_key: MasterKey) -> anyhow::Result<SearchClient> {
    let url = match url {
        Some(url) => url,
        None => Url::parse(DEFAULT_URL)?,
    };
    SearchClient::connect(url, master_key)
}

pub struct SearchClient {
    url: Url,
    master_key: MasterKey,
    agent: ureq::Agent,
}

impl SearchClient {
    /// Connect to Meilisearch.
    ///
    /// `master_key` can be obtained via the Meilisearch could console,
    /// or set via the `--master-key` option when running a local instance.
    pub fn connect(url: Url, master_key: MasterKey) -> anyhow::Result<Self> {
        let this = Self {
            url,
            master_key,
            agent: ureq::Agent::new_with_defaults(),
        };

        this.check_master_key()?;

        Ok(this)
    }

    /// Create an index from `documents`.
    ///
    /// If an index with the same name already exists, it is deleted first.
    pub fn index(&self, index: &str, documents: &[Document]) -> anyhow::Result<()> {
        if self.index_exists(index)? {
            self.delete_index(index).context("failed to delete index")?; // delete existing index
        }
        self.create_index(index).context("failed to create index")?;
        self.add_or_replace_documents(index, documents)
            .context("failed to add documents")?;
        println!("created index {index:?}");
        Ok(())
    }

    /// Query a specific index in the database.
    pub fn query(
        &self,
        index: &str,
        q: &str,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Document>> {
        let limit = limit.unwrap_or(20).to_string();
        let mut url = self.route(&["indexes", index, "search"])?;
        url.query_pairs_mut()
            .append_pair("q", q)
            .append_pair("limit", &limit);

        let result: QueryResult<Document> = self.get(&url).call()?.into_body().read_json()?;

        Ok(result.hits)
    }

    fn index_exists(&self, index: &str) -> anyhow::Result<bool> {
        match self.get(&self.route(&["indexes", index])?).call() {
            Ok(_) => Ok(true),
            Err(ureq::Error::StatusCode(404)) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn create_index(&self, index: &str) -> anyhow::Result<()> {
        self.post(&self.route(&["indexes"])?)
            .send_json(serde_json::json!({ "uid": index, "primaryKey": Document::PRIMARY_KEY }))?;
        Ok(())
    }

    fn add_or_replace_documents(&self, index: &str, documents: &[Document]) -> anyhow::Result<()> {
        // Meilisearch uses a queue for indexing operations.

        // This call enqueues a task which we have to poll for completion
        let task: Task = self
            .post(&self.route(&["indexes", index, "documents"])?)
            .send_json(documents)?
            .into_body()
            .read_json()?;
        self.wait_for_task(task)?;

        Ok(())
    }

    fn delete_index(&self, index: &str) -> anyhow::Result<()> {
        let task: Task = self
            .delete(&self.route(&["indexes", index])?)
            .call()?
            .into_body()
            .read_json()?;
        self.wait_for_task(task).context("while waiting for task")?;
        Ok(())
    }

    fn wait_for_task(&self, mut task: Task) -> anyhow::Result<()> {
        let task_url = self.route(&["tasks", &task.uid.to_string()])?;
        loop {
            if task.check_status()?.is_break() {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(1));
            task = self.get(&task_url).call()?.into_body().read_json()?;
        }

        Ok(())
    }

    fn check_master_key(&self) -> anyhow::Result<()> {
        // `/keys` can only be called with a valid master key
        self.get(&self.route(&["keys"])?).call()?;
        Ok(())
    }

    /// The URL of an API route: `["indexes", "foo"]` is `{url}/indexes/foo`.
    fn route(&self, segments: &[&str]) -> anyhow::Result<Url> {
        crate::with_path_segments(&self.url, segments)
    }

    fn get(&self, url: &Url) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .get(url.as_str())
            .header("Authorization", &self.master_key.authorization_header())
    }

    fn post(&self, url: &Url) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        self.agent
            .post(url.as_str())
            .header("Authorization", &self.master_key.authorization_header())
    }

    fn delete(&self, url: &Url) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .delete(url.as_str())
            .header("Authorization", &self.master_key.authorization_header())
    }
}

#[derive(serde::Deserialize)]
struct QueryResult<T> {
    hits: Vec<T>,
}

#[derive(serde::Deserialize)]
struct Task {
    #[serde(alias = "taskUid")]
    uid: u64,
    status: TaskStatus,
    error: Option<TaskError>,
}

#[derive(serde::Deserialize)]
struct TaskError {
    message: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum TaskStatus {
    Enqueued,
    Processing,
    Succeeded,
    Failed,
    Canceled,
}

impl Task {
    fn check_status(&self) -> anyhow::Result<ControlFlow<()>> {
        match self.status {
            TaskStatus::Enqueued | TaskStatus::Processing => Ok(ControlFlow::Continue(())),

            TaskStatus::Succeeded => Ok(ControlFlow::Break(())),

            TaskStatus::Failed => {
                #[expect(clippy::unwrap_used)]
                let msg = self.error.as_ref().unwrap().message.as_str();
                anyhow::bail!("task failed: {msg}")
            }
            TaskStatus::Canceled => anyhow::bail!("task was canceled"),
        }
    }
}
