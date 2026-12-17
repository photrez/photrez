//! App-wide memory policy and the Performance settings choices.
//!
//! One byte cap covers every tab: derived caches are evicted first, then the
//! oldest history on inactive tabs, and the active tab is trimmed last.

use gpui_kit::Context;
use photrez_gpu::ViewportMode;

use super::App;
use crate::services::memory;
use crate::services::settings::SettingsStore;

impl App {
    /// The values the Performance settings section renders.
    pub(crate) fn performance_snapshot(&self) -> crate::state::PerformanceSnapshot {
        crate::state::PerformanceSnapshot {
            memory_used_bytes: self.memory_used_bytes(),
            memory_limit_bytes: self.memory_limit_bytes,
            // The effective renderer: Auto is CPU-only where no GPU backend
            // exists, so the section never claims a GPU path that cannot run.
            gpu_auto: self.gpu_viewport.enabled(),
            memory_limit_mb: self.memory_limit_mb,
            history_states: self.history_states,
        }
    }

    pub(crate) fn refresh_performance_snapshot(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.performance_snapshot();
        self.state
            .update(cx, |state, _| state.performance = snapshot);
    }

    /// Bytes retained by history and the derived caches across every tab.
    pub(crate) fn memory_used_bytes(&self) -> u64 {
        let mut bytes = self.viewport_cache.bytes() + self.gpu_viewport.cache_bytes();
        if let Some(cache) = &self.projection_cache {
            bytes += cache.bytes();
        }
        for id in &self.document_tabs {
            if let Some(session) = self.sessions.get(id) {
                bytes += session.loaded_document().document.history_bytes();
            }
        }
        bytes
    }

    /// Apply a renderer choice now and persist it.
    pub(crate) fn set_gpu_viewport_mode(&mut self, mode: ViewportMode, cx: &mut Context<Self>) {
        let was_healthy = self.gpu_viewport.healthy();
        self.gpu_mode = mode;
        if let Some(settings) = &self.settings {
            settings.write(photrez_gpu::SETTINGS_KEY, mode.as_setting());
        }
        self.gpu_viewport.set_mode(mode);
        if !mode.enabled() && was_healthy {
            // The CPU canvas may be stale while the GPU owned the paint.
            self.recover_cpu_after_gpu_refusal(cx);
        }
        self.refresh_performance_snapshot(cx);
        cx.notify();
    }

    /// Apply a memory cap (MiB, `None` for Auto) and evict down to it.
    pub(crate) fn set_memory_limit(&mut self, limit_mb: Option<u32>, cx: &mut Context<Self>) {
        self.memory_limit_mb = limit_mb;
        self.memory_limit_bytes = match limit_mb {
            Some(mib) => u64::from(mib) * memory::MIB,
            None => memory::auto_limit_bytes(memory::physical_ram_bytes()),
        };
        if let Some(settings) = &self.settings {
            settings.write(
                memory::LIMIT_KEY,
                &limit_mb
                    .map(|mib| mib.to_string())
                    .unwrap_or_else(|| "auto".to_owned()),
            );
        }
        self.enforce_memory_policy();
        self.refresh_performance_snapshot(cx);
        cx.notify();
    }

    /// Apply a history depth to every open document and persist it.
    pub(crate) fn set_history_states(&mut self, states: usize, cx: &mut Context<Self>) {
        self.history_states = states;
        if let Some(settings) = &self.settings {
            settings.write(memory::HISTORY_KEY, &states.to_string());
        }
        for id in self.document_tabs.clone() {
            if let Some(session) = self.sessions.get_mut(&id) {
                session.loaded_document_mut().document.set_max_depth(states);
            }
        }
        self.enforce_memory_policy();
        self.refresh_performance_snapshot(cx);
        cx.notify();
    }

    /// Keep one byte cap across every tab: derived caches first, then the
    /// oldest history on inactive tabs, and the active tab last.
    pub(crate) fn enforce_memory_policy(&mut self) {
        let cap = self.memory_limit_bytes;
        let active = self.active_document.as_ref().map(|doc| doc.doc_id.clone());

        // Derived caches are rebuildable, so they shrink before history.
        if let Some(active) = &active {
            self.gpu_viewport.evict_inactive_documents(active);
        }
        if self.gpu_viewport.cache_bytes() > cap {
            self.gpu_viewport.set_cache_budget(cap / 2);
        }
        let viewport_cap = cap.saturating_sub(self.gpu_viewport.cache_bytes());
        self.viewport_cache.set_max_bytes(viewport_cap);
        if self.viewport_cache.bytes() + self.gpu_viewport.cache_bytes() > cap {
            self.projection_cache = None;
            self.projection_key = None;
        }

        // The per-entry costs are already on each history entry, so the common
        // under-budget path never walks tiles.
        let approximate: u64 = self
            .document_tabs
            .iter()
            .filter_map(|id| self.sessions.get(id))
            .map(|session| {
                session
                    .loaded_document()
                    .document
                    .approximate_history_bytes()
            })
            .sum();
        let derived = self.viewport_cache.bytes() + self.gpu_viewport.cache_bytes();
        if derived + approximate <= cap {
            return;
        }

        let cache_bytes = self.viewport_cache.bytes()
            + self.gpu_viewport.cache_bytes()
            + self
                .projection_cache
                .as_ref()
                .map_or(0, |cache| cache.bytes());
        let budget = cap.saturating_sub(cache_bytes);
        let total: u64 = self
            .document_tabs
            .iter()
            .filter_map(|id| self.sessions.get(id))
            .map(|session| session.loaded_document().document.history_bytes())
            .sum();
        if total <= budget {
            return;
        }
        let mut excess = total - budget;
        let active_id = active.as_deref();
        for id in self.document_tabs.clone() {
            if excess == 0 {
                break;
            }
            if Some(id.as_str()) == active_id {
                continue;
            }
            let Some(session) = self.sessions.get_mut(&id) else {
                continue;
            };
            let document = &mut session.loaded_document_mut().document;
            let bytes = document.history_bytes();
            document.trim_to_byte_budget(bytes.saturating_sub(excess));
            excess = excess.saturating_sub(bytes - document.history_bytes());
        }
        if excess > 0
            && let Some(active) = active
            && let Some(session) = self.sessions.get_mut(&active)
        {
            let document = &mut session.loaded_document_mut().document;
            let target = document.history_bytes().saturating_sub(excess);
            document.trim_to_byte_budget(target);
        }
    }
}
