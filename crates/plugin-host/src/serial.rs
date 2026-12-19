use crate::{Access, Host, SerialEffect, SerialExtensions, SerialSurface, registry::Entry};
use rustcom_plugin_api::{
    SERIAL_EXTENSION_VERSION, SERIAL_QUERY_INPUT, SerialResult, valid_fields,
};
use std::collections::HashSet;

impl Entry {
    /// Validate the entire publication, both when listing and at dispatch.
    pub(super) fn extensions(&self) -> Option<&SerialExtensions> {
        let m = &self.manifest;
        let ext = m.serial_extensions.as_ref()?;
        if !self.enabled || m.protocol() < 4 || !ext.valid() {
            return None;
        }
        for a in &ext.actions {
            // The command's declared effect is authoritative; no plugin IDs are special-cased.
            let cmd = m.commands.iter().find(|c| c.id == a.command)?;
            if !m.allows("serial.exchange")
                || !m.allows("serial.control")
                || !cmd.serial
                || !cmd.fields.is_empty()
            {
                return None;
            }
        }
        Some(ext)
    }
}

#[derive(Debug, Clone)]
pub struct SerialUpdate {
    pub plugin: String,
    pub generation: u64,
    pub call_id: u64,
    pub panel: String,
    pub fields: Vec<[String; 2]>,
}

pub(super) struct Call {
    plugin: String,
    generation: u64,
    call_id: u64,
    panel: Option<String>,
    effect: SerialEffect,
}

#[derive(Default)]
pub(super) struct State {
    grants: HashSet<(String, SerialEffect)>,
    pub(super) pending: Option<Call>,
    // Only one command can run at once. Keep at most its latest result.
    ready: Option<SerialUpdate>,
}
impl State {
    pub(super) fn pending_matches(&self, id: &str) -> bool {
        self.pending.as_ref().is_some_and(|call| call.plugin == id)
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.grants.retain(|(plugin, _)| plugin != id);
        if self.ready.as_ref().is_some_and(|u| u.plugin == id) {
            self.ready = None;
        }
        if self.pending.as_ref().is_some_and(|call| call.plugin == id) {
            self.pending = None;
        }
    }
}

impl Host {
    pub fn serial_granted(&self, id: &str, effect: SerialEffect) -> bool {
        self.access_for(id).is_some_and(Access::connected)
            && self.serial.grants.contains(&(id.to_owned(), effect))
    }

    pub fn set_serial_grant(
        &mut self,
        id: &str,
        effect: SerialEffect,
        granted: bool,
    ) -> Result<(), String> {
        let key = (id.to_owned(), effect);
        if granted {
            self.connected_for(id)?;
            if !self.entries[self.index(id)?]
                .extensions()
                .is_some_and(|e| e.actions.iter().any(|a| a.effect == effect))
            {
                return Err("插件未启用或未声明允许的串口扩展".into());
            }
            self.serial.grants.insert(key);
        } else {
            self.serial.grants.remove(&key);
            if self
                .serial
                .pending
                .as_ref()
                .is_some_and(|c| c.plugin == id && c.effect == effect)
            {
                self.cancel_plugin(id);
            }
            if effect == SerialEffect::Query
                && self.serial.ready.as_ref().is_some_and(|u| u.plugin == id)
            {
                self.serial.ready = None;
            }
        }
        Ok(())
    }

    pub fn invoke_serial(
        &mut self,
        id: &str,
        panel: Option<&str>,
        action: &str,
        generation: u64,
    ) -> Result<u64, String> {
        let surface = panel.map_or(SerialSurface::Toolbar, SerialSurface::Panel);
        self.invoke_serial_at(id, surface, action, generation)
    }

    pub fn invoke_serial_at(
        &mut self,
        id: &str,
        surface: SerialSurface<'_>,
        action: &str,
        generation: u64,
    ) -> Result<u64, String> {
        if self.connected_for(id)?.generation() != generation {
            return Err("串口会话已变更".into());
        }
        if self.serial.pending.is_some() {
            return Err("请等待当前串口扩展操作结束".into());
        }
        let ext = self.entries[self.index(id)?]
            .extensions()
            .ok_or("串口扩展不可用")?;
        let allowed = match surface {
            SerialSurface::Panel(key) => {
                &ext.panels
                    .iter()
                    .find(|p| p.id == key)
                    .ok_or("未知面板")?
                    .actions
            }
            SerialSurface::Toolbar => &ext.toolbar,
            SerialSurface::Floating => &ext.floating,
        };
        let a = ext
            .actions
            .iter()
            .find(|a| a.id == action && allowed.contains(&a.id))
            .ok_or("此位置未开放该操作")?;
        let effect = a.effect;
        if !self.serial_granted(id, effect) {
            return Err("当前会话未授权此操作".into());
        }
        let (panel, input) = match surface {
            SerialSurface::Panel(key) => (Some(key.to_owned()), SERIAL_QUERY_INPUT),
            SerialSurface::Toolbar | SerialSurface::Floating => (None, ""),
        };
        let command = a.command.clone();
        self.invoke(id, &command, input)?;
        self.serial.pending = Some(Call {
            plugin: id.into(),
            generation,
            call_id: self.sequence,
            panel,
            effect,
        });
        Ok(self.sequence)
    }

    pub(super) fn finish_serial(&mut self, call: Call, output: String) -> Result<String, String> {
        if self.connected_for(&call.plugin)?.generation() != call.generation
            || !self.serial_granted(&call.plugin, call.effect)
        {
            return Err("会话或授权已变更".into());
        }
        let Some(panel) = call.panel else {
            return Ok(output);
        };
        let target = self.entries[self.index(&call.plugin)?]
            .extensions()
            .and_then(|e| e.panels.iter().find(|p| p.id == panel))
            .ok_or("面板已移除")?;
        let mut result: SerialResult =
            serde_json::from_str(&output).map_err(|_| "无效的串口查询结果")?;
        if result.version != SERIAL_EXTENSION_VERSION || !valid_fields(&result.fields) {
            return Err("串口查询结果版本或字段无效".into());
        }
        result.fields.retain(|[key, _]| target.fields.contains(key));
        self.serial.ready = Some(SerialUpdate {
            plugin: call.plugin,
            generation: call.generation,
            call_id: call.call_id,
            panel,
            fields: result.fields,
        });
        Ok("串口查询完成".into())
    }

    pub fn drain_serial(&mut self) -> Vec<SerialUpdate> {
        self.serial
            .ready
            .take()
            .filter(|u| {
                self.access_for(&u.plugin)
                    .is_some_and(|access| access.connected() && access.generation() == u.generation)
            })
            .into_iter()
            .collect()
    }
}
