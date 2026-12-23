use crate::{ExtensionOutcome, Host, registry::Entry};
use rustcom_plugin_api::{
    SerialExecuteResult, SerialExtensionInput, SerialPage, SerialPreviewResult,
};
use std::collections::HashSet;

impl Entry {
    /// Validate the entire extension publication, both when listing and at dispatch.
    pub(super) fn extensions(&self) -> Option<&rustcom_plugin_api::SerialExtensions> {
        let manifest = &self.manifest;
        let ext = manifest.serial_extensions.as_ref()?;
        if !self.enabled || manifest.protocol() < 8 || !ext.valid() {
            return None;
        }
        if ext.observe && !manifest.allows("serial.observe") {
            return None;
        }
        for command_id in ext.describe.iter().chain(&ext.preview) {
            let command = manifest.commands.iter().find(|c| &c.id == command_id)?;
            if !manifest.allows("command") || command.serial || !command.fields.is_empty() {
                return None;
            }
        }
        if let Some(command_id) = &ext.execute {
            let command = manifest.commands.iter().find(|c| &c.id == command_id)?;
            let allowed = if ext.observe {
                manifest.allows("command") && !command.serial
            } else {
                manifest.allows("serial.exchange") && manifest.allows("serial.control") && command.serial
            };
            if !allowed || !command.fields.is_empty() {
                return None;
            }
        }
        if let Some(decode) = &ext.decode {
            // Decoding a clicked log record is an offline, zero-field command so it
            // works without owning or disturbing the active serial transaction.
            let command = manifest.commands.iter().find(|c| c.id == decode.command)?;
            if !manifest.allows("command") || command.serial || !command.fields.is_empty() {
                return None;
            }
        }
        Some(ext)
    }
}

pub(super) struct Call {
    pub(super) plugin: String,
    pub(super) token: u64,
    pub(super) generation: u64,
}

#[derive(Default)]
pub(super) struct State {
    grants: HashSet<String>,
    pub(super) pending: Option<Call>,
}

impl State {
    pub(super) fn pending_matches(&self, id: &str, token: u64, generation: u64) -> bool {
        self.pending.as_ref().is_some_and(|call| {
            call.plugin == id && call.token == token && call.generation == generation
        })
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.grants.remove(id);
        if self.pending.as_ref().is_some_and(|call| call.plugin == id) {
            self.pending = None;
        }
    }
}

impl Host {
    /// Whether the user has explicitly activated this plugin's serial extension.
    /// Activation is independent from the serial connection; serial execution still
    /// requires a connected session and matching generation.
    pub fn serial_granted(&self, id: &str) -> bool {
        self.serial.grants.contains(id)
    }

    pub fn set_serial_grant(&mut self, id: &str, granted: bool) -> Result<(), String> {
        if granted {
            let entry = &self.entries[self.index(id)?];
            if !entry.enabled || entry.extensions().is_none() {
                return Err("插件未声明有效的串口扩展".into());
            }
            self.serial.grants.insert(id.to_owned());
        } else {
            self.serial.grants.remove(id);
            if self.observer_extension(id) {
                self.unobserve(id);
                for job in &mut self.jobs {
                    if job.id == id && matches!(job.extension(), Some(crate::ExtensionJob::Execute { .. })) {
                        job.cancel();
                    }
                }
            }
            if self
                .serial
                .pending
                .as_ref()
                .is_some_and(|call| call.plugin == id)
            {
                self.serial.pending = None;
                self.cancel_plugin(id);
            }
        }
        Ok(())
    }

    /// Start a server-described extension page query (offline, no serial binding).
    pub fn invoke_extension_describe(&mut self, id: &str, token: u64) -> Result<(), String> {
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled {
            return Err("插件未启用".into());
        }
        let command = entry
            .extensions()
            .and_then(|ext| ext.describe.clone())
            .ok_or_else(|| "插件未声明串口扩展页面".to_string())?;
        self.invoke_internal(id, &command, "", None, Some(crate::ExtensionJob::Describe(token)))
    }

    /// Start an offline frame-preview invocation. Preview never touches serial.
    pub fn invoke_extension_preview(
        &mut self,
        id: &str,
        token: u64,
        input: &str,
    ) -> Result<(), String> {
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled {
            return Err("插件未启用".into());
        }
        let command = entry
            .extensions()
            .and_then(|ext| ext.preview.clone())
            .ok_or_else(|| "插件未声明帧预览能力".to_string())?;
        if !self.serial_granted(id) {
            return Err("当前扩展未激活".into());
        }
        let parsed: SerialExtensionInput = serde_json::from_str(input)
            .map_err(|_| "无效的串口扩展预览输入".to_string())?;
        if !parsed.valid() {
            return Err("串口扩展预览输入字段无效".into());
        }
        let canonical = serde_json::to_string(&parsed).map_err(|error| error.to_string())?;
        self.invoke_internal(
            id,
            &command,
            &canonical,
            None,
            Some(crate::ExtensionJob::Preview(token)),
        )
    }

    pub(super) fn observer_extension(&self, id: &str) -> bool {
        self.index(id).ok().and_then(|i| self.entries[i].extensions()).is_some_and(|ext| ext.observe)
    }

    /// Only attach to the exact session shown on the terminal. A plugin tab
    /// may have selected a different port or already started its own observer.
    pub fn observe_extension(&mut self, id: &str, terminal: u64) -> Result<(), String> {
        if !self.serial_granted(id) || !self.observer_extension(id) {
            return Err("观察扩展未激活".into());
        }
        if self.connected_for(id)?.generation() != terminal {
            return Err("插件端口与串口页不同，请选择跟随串口页".into());
        }
        if !self.observing(id) {
            self.observe(id)?;
        }
        Ok(())
    }

    /// Execute observer rules offline. Only serial executions enter the shared FIFO.
    pub fn invoke_extension_execute(
        &mut self,
        id: &str,
        token: u64,
        generation: u64,
        input: &str,
    ) -> Result<(), String> {
        let offline = self.observer_extension(id);
        if !offline && self.serial.pending.is_some() {
            return Err("请等待当前串口扩展操作结束".into());
        }
        if !offline && self.connected_for(id)?.generation() != generation {
            return Err("串口会话已变更".into());
        }
        if !self.serial_granted(id) {
            return Err("当前扩展未激活或未授权串口操作".into());
        }
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled {
            return Err("插件未启用".into());
        }
        let command = entry
            .extensions()
            .and_then(|ext| ext.execute.clone())
            .ok_or_else(|| "插件未声明串口扩展执行能力".to_string())?;
        let parsed: SerialExtensionInput = serde_json::from_str(input)
            .map_err(|_| "无效的串口扩展执行输入".to_string())?;
        if !parsed.valid() {
            return Err("串口扩展执行输入字段无效".into());
        }
        let canonical = serde_json::to_string(&parsed).map_err(|error| error.to_string())?;
        self.invoke_internal(
            id,
            &command,
            &canonical,
            None,
            Some(crate::ExtensionJob::Execute { token, generation, offline }),
        )?;
        if offline {
            return Ok(());
        }
        self.serial.pending = Some(Call {
            plugin: id.to_owned(),
            token,
            generation,
        });
        Ok(())
    }

    pub(super) fn finish_extension_call(
        &mut self,
        plugin: &str,
        job: crate::ExtensionJob,
        result: Result<String, String>,
    ) -> ExtensionOutcome {
        match job {
            crate::ExtensionJob::Describe(token) => {
                let result = result.and_then(|output| {
                    let page: SerialPage = serde_json::from_str(&output)
                        .map_err(|_| "无效的串口扩展页面".to_string())?;
                    if !page.valid() {
                        return Err("串口扩展页面字段无效".into());
                    }
                    Ok(page)
                });
                ExtensionOutcome::Page {
                    plugin: plugin.to_owned(),
                    token,
                    result,
                }
            }
            crate::ExtensionJob::Preview(token) => {
                let result = result.and_then(|output| {
                    let preview: SerialPreviewResult = serde_json::from_str(&output)
                        .map_err(|_| "无效的串口扩展预览结果".to_string())?;
                    if !preview.valid() {
                        return Err("串口扩展预览结果字段无效".into());
                    }
                    Ok(preview)
                });
                ExtensionOutcome::Preview {
                    plugin: plugin.to_owned(),
                    token,
                    result,
                }
            }
            crate::ExtensionJob::Execute { token, generation, offline } => {
                let pending = self
                    .serial
                    .pending_matches(plugin, token, generation);
                if pending {
                    self.serial.pending = None;
                }
                let session_ok = self.serial_granted(plugin) && (offline || (pending && self
                    .connected_for(plugin)
                    .is_ok_and(|access| access.generation() == generation)));
                let result = match result {
                    Ok(_output) if !session_ok => Err("会话或授权已变更".into()),
                    Ok(output) => {
                        let executed: Result<SerialExecuteResult, String> =
                            serde_json::from_str(&output)
                                .map_err(|_| "无效的串口扩展执行结果".to_string());
                        match executed {
                            Ok(value) if !value.valid() => Err("串口扩展执行结果字段无效".into()),
                            other => other,
                        }
                    }
                    Err(error) => Err(error),
                };
                ExtensionOutcome::Execute {
                    plugin: plugin.to_owned(),
                    token,
                    generation,
                    result,
                }
            }
        }
    }
}
