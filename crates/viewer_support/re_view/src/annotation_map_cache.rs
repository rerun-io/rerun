use std::sync::Arc;

use ahash::HashMap;
use nohash_hasher::IntMap;
use re_byte_size::{MemUsageTree, MemUsageTreeCapture, SizeBytes as _};
use re_chunk_store::LatestAtQuery;
use re_entity_db::{EntityDb, EntityPath};

use re_query::ComponentState;
use re_sdk_types::archetypes::AnnotationContext;
use re_viewer_context::{Annotations, Cache, CacheEntryAccess, StoreViewContext};

#[derive(Clone, re_byte_size::SizeBytes)]
pub enum AnnotationLookup {
    Ready(Option<Arc<Annotations>>),
    Pending(Option<Arc<Annotations>>),
}

impl AnnotationLookup {
    /// The nearest loaded annotations, even if a closer context is still pending.
    pub fn annotations(&self) -> Option<&Annotations> {
        match self {
            Self::Ready(value) | Self::Pending(value) => value.as_deref(),
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }
}

struct Key<'a> {
    db: &'a EntityDb,
    query: &'a LatestAtQuery,
    entity: &'a EntityPath,
}

/// Caches annotation contexts by latest-at query and entity path for one recording and one frame.
///
/// [`Self::find`] shares ancestor entries across visualizers through [`StoreViewContext::memoizer_read_or_compute`],
/// so descendants that inherit the same context do not query or decode it again.
#[derive(Default)]
pub struct AnnotationMapCache {
    maps: HashMap<LatestAtQuery, IntMap<EntityPath, AnnotationLookup>>,
}

impl AnnotationMapCache {
    /// Finds the nearest loaded context and whether pending data could change that choice.
    pub fn find(
        ctx: &StoreViewContext<'_>,
        query: &LatestAtQuery,
        entity: &EntityPath,
    ) -> AnnotationLookup {
        ctx.memoizer_read_or_compute::<Self, _, _>(&Key {
            db: ctx.db,
            query,
            entity,
        })
    }
}

impl CacheEntryAccess<Key<'_>, AnnotationLookup> for AnnotationMapCache {
    fn read(&self, key: &Key<'_>) -> Option<AnnotationLookup> {
        self.maps.get(key.query)?.get(key.entity).cloned()
    }

    fn compute(&mut self, key: &Key<'_>) -> AnnotationLookup {
        let map = self.maps.entry(key.query.clone()).or_default();
        let engine = key.db.storage_engine();
        let component = AnnotationContext::descriptor_context().component;
        let mut inherited = AnnotationLookup::Ready(None);
        let mut descendants = Vec::new();
        for path in std::iter::successors(Some(key.entity.clone()), EntityPath::parent) {
            if let Some(cached) = map.get(&path) {
                inherited = cached.clone();
                break;
            }

            let results = engine.cache().latest_at(
                re_chunk_store::ChunkTrackingMode::Report,
                key.query,
                &path,
                [component],
            );
            if let Some(context) = results.component_mono(component) {
                inherited = AnnotationLookup::Ready(Some(Arc::new(Annotations::from_context(
                    results.max_index().1,
                    context,
                ))));
                map.insert(path, inherited.clone());
                break;
            }
            let pending = matches!(results.get(component), ComponentState::NotLoaded);
            descendants.push((path, pending));
        }

        // A missing path affects its descendants, not the ancestor supplying the fallback.
        for (path, pending) in descendants.into_iter().rev() {
            if pending && let AnnotationLookup::Ready(value) = inherited {
                inherited = AnnotationLookup::Pending(value);
            }
            map.insert(path, inherited.clone());
        }

        inherited
    }
}

impl Cache for AnnotationMapCache {
    fn name(&self) -> &'static str {
        "AnnotationMapCache"
    }

    fn begin_frame(&mut self) {
        // The stored annotation contexts are dependent on the current latest-at query which may change every frame.
        // But they're also fairly cheap to compute, just not so cheap that we want to do it
        // for every visualizer that needs it, so we cache them per frame.
        self.maps.clear();
    }

    fn on_store_events(&mut self, events: &[&re_chunk_store::ChunkStoreEvent], _db: &EntityDb) {
        // Viewer-control queries can run between store updates without starting a UI frame.
        if !events.is_empty() {
            self.maps.clear();
        }
    }

    fn purge_memory(&mut self) {
        self.maps.clear();
    }
}

impl MemUsageTreeCapture for AnnotationMapCache {
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        MemUsageTree::Bytes(self.maps.total_size_bytes())
    }
}

#[cfg(test)]
mod tests {
    use re_log_types::{TimePoint, TimelineName};
    use re_test_context::TestContext;

    use super::*;

    #[test]
    fn parent_arrival_invalidates_cached_descendants_without_a_new_frame() {
        let mut ctx = TestContext::new();
        let query = LatestAtQuery::latest(TimelineName::log_tick());
        let entity = EntityPath::from("scene/points");
        let lookup = |ctx: &mut TestContext| {
            let (db, cache) = ctx
                .store_hub
                .get_mut()
                .entity_db_and_cache(&ctx.recording_store_id, &ctx.view_class_registry)
                .unwrap();
            cache.memoizer_read_or_compute::<AnnotationMapCache, _, _>(&Key {
                db,
                query: &query,
                entity: &entity,
            })
        };
        assert!(matches!(lookup(&mut ctx), AnnotationLookup::Ready(None)));
        ctx.log_entity("scene", |builder| {
            builder
                .with_archetype_auto_row(TimePoint::STATIC, &AnnotationContext::new([(1, "one")]))
        });
        assert!(matches!(lookup(&mut ctx), AnnotationLookup::Ready(Some(_))));
    }
}
