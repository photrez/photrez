// Multi-layer arms commit one gesture in one begin_forward/finish_forward pair.
// Validation is all-or-nothing before any mutation.

use super::*;
use crate::engine::duplicate_name::next_duplicate_name;

fn e_invalid(msg: &str) -> ProtocolError {
    ProtocolError {
        code: "E_INVALID".to_string(),
        message: msg.to_string(),
    }
}

impl DocumentCore {
    /// Resolve `ids` to positions in envelope order, rejecting empty lists,
    /// repeated ids and unknown ids before any mutation.
    fn batch_positions(&self, ids: &[String], command: &str) -> Result<Vec<usize>, ProtocolError> {
        if ids.is_empty() {
            return Err(e_invalid(&format!("{command} needs at least one layer id")));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut resolved = Vec::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id.as_str()) {
                return Err(e_invalid(&format!(
                    "{command} received the layer id {id} twice"
                )));
            }
            let pos = self
                .layers
                .position_by_id(id)
                .ok_or_else(|| e_invalid(&format!("{command} found no layer with id {id}")))?;
            resolved.push(pos);
        }
        Ok(resolved)
    }

    /// Dispatch the multi-layer command family to its arm.
    pub(super) fn apply_batch_arm(&mut self, command: Command) -> Result<(), ProtocolError> {
        match command {
            Command::GroupTransformLayers { patches } => self.apply_group_transform(&patches),
            Command::SetLayersVisible { ids, visible } => {
                self.apply_shared_meta(&ids, "Set Visible", |layer| {
                    if layer.visible == visible {
                        return false;
                    }
                    layer.visible = visible;
                    true
                })
            }
            Command::SetLayersLocked { ids, kind, locked } => {
                self.apply_shared_meta(&ids, "Set Lock", |layer| {
                    let current = match kind {
                        LockKind::Base => Some(layer.locked),
                        LockKind::Transparency => layer.lock_transparency,
                        LockKind::Position => layer.lock_position,
                        LockKind::Rotation => layer.lock_rotation,
                    };
                    if current.unwrap_or(false) == locked {
                        return false;
                    }
                    match kind {
                        LockKind::Base => layer.locked = locked,
                        LockKind::Transparency => layer.lock_transparency = Some(locked),
                        LockKind::Position => layer.lock_position = Some(locked),
                        LockKind::Rotation => layer.lock_rotation = Some(locked),
                    }
                    true
                })
            }
            Command::SetLayersOpacity { ids, opacity } => {
                if !opacity.is_finite() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "SetLayersOpacity value must be finite".to_string(),
                    });
                }
                let clamped = opacity.clamp(0.0, 1.0);
                self.apply_shared_meta(&ids, "Set Opacity", |layer| {
                    if layer.opacity == clamped {
                        return false;
                    }
                    layer.opacity = clamped;
                    true
                })
            }
            Command::SetLayersBlendMode { ids, mode } => {
                self.apply_shared_meta(&ids, "Set Blend Mode", |layer| {
                    if layer.blend_mode == mode {
                        return false;
                    }
                    layer.blend_mode = mode.clone();
                    true
                })
            }
            Command::DeleteLayers { ids } => self.apply_delete_layers(&ids),
            Command::DuplicateLayers { ids, new_ids } => {
                self.apply_duplicate_layers(&ids, &new_ids)
            }
            _ => unreachable!("non-batch command reached batch arm"),
        }
    }

    fn apply_group_transform(
        &mut self,
        patches: &[TransformLayerEntry],
    ) -> Result<(), ProtocolError> {
        let ids: Vec<String> = patches.iter().map(|entry| entry.id.clone()).collect();
        let positions = self.batch_positions(&ids, "groupTransformLayers")?;
        for entry in patches {
            let patch = &entry.transform;
            if ![
                patch.x,
                patch.y,
                patch.scale_x,
                patch.scale_y,
                patch.rotation,
            ]
            .iter()
            .all(|value| value.is_finite())
            {
                return Err(e_invalid(&format!(
                    "groupTransformLayers entry for {} carries a non-finite number",
                    entry.id
                )));
            }
        }
        // Skip entries whose absolute transform already matches the layer;
        // an all-no-op gesture would otherwise fake a dirty commit.
        let changed: Vec<(usize, PtzLayer, &TransformLayerEntry)> = patches
            .iter()
            .zip(&positions)
            .filter_map(|(entry, &pos)| {
                let layer = self.layers.get(pos)?;
                transform_differs(layer, entry).then(|| (pos, layer.clone(), entry))
            })
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        for (_, layer, entry) in &changed {
            if let Some(reason) = transform_lock_violation(layer, &entry.transform) {
                return Err(e_invalid(&format!(
                    "groupTransformLayers on {}: {reason}",
                    entry.id
                )));
            }
        }
        let begin = self.begin_forward("Transform Layers");
        for (pos, mut layer, entry) in changed {
            let old_transform = layer.transform.clone();
            layer.transform.x = entry.transform.x;
            layer.transform.y = entry.transform.y;
            layer.transform.scale_x = entry.transform.scale_x;
            layer.transform.scale_y = entry.transform.scale_y;
            layer.transform.rotation = entry.transform.rotation;
            if let Some(flip_h) = entry.transform.flip_h {
                layer.transform.flip_h = flip_h;
            }
            if let Some(flip_v) = entry.transform.flip_v {
                layer.transform.flip_v = flip_v;
            }
            let frame_size = crate::engine::canvas_transform::layer_frame_size(&layer);
            if let Some(mask) = layer.mask.as_mut() {
                crate::engine::mask::apply_linked_mask_transform_delta(
                    &old_transform,
                    &layer.transform,
                    frame_size,
                    mask,
                );
            }
            self.layers = self.layers.replaced(pos, layer);
        }
        self.finish_forward(begin);
        Ok(())
    }

    fn apply_shared_meta(
        &mut self,
        ids: &[String],
        label: &str,
        mut apply: impl FnMut(&mut PtzLayer) -> bool,
    ) -> Result<(), ProtocolError> {
        self.batch_positions(ids, label)?;
        // Discover the changed subset on cloned values first, so layers are
        // replaced and history is written only for real changes.
        let changed: Vec<(usize, PtzLayer)> = ids
            .iter()
            .filter_map(|id| {
                let pos = self.layers.position_by_id(id)?;
                let mut probe = self.layers.get(pos)?.clone();
                apply(&mut probe).then_some((pos, probe))
            })
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        let begin = self.begin_forward(label);
        for (pos, mut layer) in changed {
            apply(&mut layer);
            self.layers = self.layers.replaced(pos, layer);
        }
        self.finish_forward(begin);
        Ok(())
    }

    fn apply_delete_layers(&mut self, ids: &[String]) -> Result<(), ProtocolError> {
        let positions = self.batch_positions(ids, "deleteLayers")?;
        let mut order: Vec<usize> = (0..ids.len()).collect();
        order.sort_unstable_by_key(|&index| std::cmp::Reverse(positions[index]));
        let begin = self.begin_forward("Delete Layer");
        for &index in &order {
            self.layers = self.layers.removed(positions[index]);
        }
        self.finish_forward(begin);
        Ok(())
    }

    fn apply_duplicate_layers(
        &mut self,
        ids: &[String],
        new_ids: &[String],
    ) -> Result<(), ProtocolError> {
        if ids.len() != new_ids.len() {
            return Err(e_invalid("duplicateLayers needs one new id per source id"));
        }
        // Every structural mistake is rejected before the first mutation.
        let positions = self.batch_positions(ids, "duplicateLayers")?;
        let mut seen = std::collections::BTreeSet::new();
        for (index, new_id) in new_ids.iter().enumerate() {
            if new_id.is_empty() {
                return Err(e_invalid(&format!(
                    "duplicateLayers needs a non-empty new id at index {index}"
                )));
            }
            if !seen.insert(new_id.as_str()) {
                return Err(e_invalid(&format!(
                    "duplicateLayers received the new id {new_id} twice"
                )));
            }
            if self.layers.position_by_id(new_id).is_some() {
                return Err(e_invalid(&format!(
                    "duplicateLayers new id already present: {new_id}"
                )));
            }
        }
        let begin = self.begin_forward("Duplicate Layer");
        let entry_seq = self.entries[begin].seq;
        // Process sources top-down: a clone is inserted at its source, so earlier
        // insertions never shift a source still to be read.
        let mut order: Vec<usize> = (0..ids.len()).collect();
        order.sort_unstable_by_key(|&index| std::cmp::Reverse(positions[index]));
        for index in order {
            let new_id = &new_ids[index];
            let pos = positions[index];
            let Some(src) = self.layers.get(pos).cloned() else {
                continue;
            };
            let src_id = src.id.clone();
            let has_mask = src.mask.is_some();
            let names: Vec<&str> = self.layers.0.iter().map(|l| l.name.as_str()).collect();
            let name = next_duplicate_name(&names, &src.name);
            let used: HashSet<ResourceId> =
                self.layers.iter().filter_map(|l| l.resource_id).collect();
            let rid = self.mint_resource(&used);
            let mut clone = src;
            clone.id = new_id.clone();
            clone.name = name;
            clone.resource_id = Some(rid);
            clone.locked = false;
            clone.is_background = None;
            clone.lock_position = None;
            clone.lock_rotation = None;
            clone.lock_transparency = None;
            self.layers = self.layers.insert_at(clone, pos);
            if has_mask {
                self.pending_mask_ops
                    .push(crate::engine::mask::PendingMaskOp::Clone {
                        entry_seq,
                        src_id,
                        dst_id: new_id.clone(),
                    });
            }
        }
        self.finish_forward(begin);
        Ok(())
    }
}

/// Why a patch may not move `layer`: base lock blocks all fields, position
/// blocks x/y, rotation blocks rotation. Scale and flips stay available.
pub(super) fn transform_lock_violation(
    layer: &PtzLayer,
    patch: &TransformPatch,
) -> Option<&'static str> {
    let transform = &layer.transform;
    let position_differs = transform.x != patch.x || transform.y != patch.y;
    let rotation_differs = transform.rotation != patch.rotation;
    let scale_differs = transform.scale_x != patch.scale_x || transform.scale_y != patch.scale_y;
    let flip_differs = patch.flip_h.is_some_and(|flip| transform.flip_h != flip)
        || patch.flip_v.is_some_and(|flip| transform.flip_v != flip);
    if layer.locked && (position_differs || rotation_differs || scale_differs || flip_differs) {
        return Some("layer is locked");
    }
    if layer.lock_position == Some(true) && position_differs {
        return Some("layer position is locked");
    }
    if layer.lock_rotation == Some(true) && rotation_differs {
        return Some("layer rotation is locked");
    }
    None
}

fn transform_differs(layer: &PtzLayer, entry: &TransformLayerEntry) -> bool {
    let patch = &entry.transform;
    let transform = &layer.transform;
    if transform.x != patch.x
        || transform.y != patch.y
        || transform.scale_x != patch.scale_x
        || transform.scale_y != patch.scale_y
        || transform.rotation != patch.rotation
    {
        return true;
    }
    if let Some(flip_h) = patch.flip_h
        && transform.flip_h != flip_h
    {
        return true;
    }
    if let Some(flip_v) = patch.flip_v
        && transform.flip_v != flip_v
    {
        return true;
    }
    false
}
