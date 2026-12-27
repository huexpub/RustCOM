use crate::{
    Update, process,
    registry::{Entry, error},
};
use rustcom_core::{Subscription, Transaction};
use rustcom_plugin_api::{Panel, Request};
use std::{path::Path, thread::JoinHandle};
use tokio::sync::{mpsc, oneshot};

pub(super) enum Task {
    Command {
        request: Request,
        binding: Option<(u64, bool, Transaction)>,
        usb_jtag: bool,
        timeout_secs: u64,
    },
    Observe {
        generation: u64,
        demo: bool,
        subscription: Subscription,
        usb_jtag: bool,
    },
}
impl Task {
    pub fn usb_jtag(&self) -> bool {
        match self {
            Self::Command { usb_jtag, .. } | Self::Observe { usb_jtag, .. } => *usb_jtag,
        }
    }
    pub fn binding(&self) -> Option<(u64, bool)> {
        match self {
            Self::Command { binding, .. } => binding.as_ref().map(|(g, d, _)| (*g, *d)),
            Self::Observe {
                generation, demo, ..
            } => Some((*generation, *demo)),
        }
    }
}
pub(super) struct Job {
    pub id: String,
    pub generation: Option<u64>,
    pub ui_request: Option<u64>,
    decode_token: Option<u64>,
    extension: Option<crate::ExtensionJob>,
    stop: Option<oneshot::Sender<()>>,
    panels: mpsc::Receiver<Panel>,
    worker: JoinHandle<Result<String, String>>,
}
impl Job {
    pub fn start(
        entry: Entry,
        task: Task,
        path: &Path,
        settings_json: Option<String>,
    ) -> Result<Self, String> {
        Self::start_with_ticket(None, entry, task, path, None, settings_json)
    }
    pub fn start_with_ticket(
        pending: Option<(u64, bool, rustcom_core::Ticket)>,
        entry: Entry,
        mut task: Task,
        path: &Path,
        ui_request: Option<u64>,
        settings_json: Option<String>,
    ) -> Result<Self, String> {
        let generation = pending
            .as_ref()
            .map(|p| p.0)
            .or_else(|| task.binding().map(|p| p.0));
        let id = entry.manifest.id.clone();
        let (cancel, mut stop) = oneshot::channel();
        let (tx, panels) = mpsc::channel(8);
        let log = path.with_file_name(if matches!(task, Task::Observe { .. }) {
            format!("observe-{id}.stderr.log")
        } else {
            "last-plugin.stderr.log".to_string()
        });
        let app_dir = path.to_path_buf();
        let worker = std::thread::Builder::new()
            .name(format!("plugin-{id}"))
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(error)?;
                rt.block_on(async move {
                    if let Some((generation, demo, ticket)) = pending {
                        let Task::Command {
                            binding,
                            timeout_secs,
                            ..
                        } = &mut task
                        else {
                            return Err("观察者不能申请串口事务".into());
                        };
                        // No child process and no device traffic until the ticket reaches the front.
                        let wait = std::time::Duration::from_secs((*timeout_secs).min(30));
                        let transaction = tokio::select! {
                            biased;
                            _ = &mut stop => return Err("已取消排队中的串口调用".into()),
                            result = tokio::time::timeout(wait, ticket.acquire()) =>
                                result.map_err(|_| "串口排队超时，未执行命令")??,
                        };
                        *binding = Some((generation, demo, transaction));
                    }
                    process::execute(entry, task, tx, stop, log, settings_json, app_dir).await
                })
            })
            .map_err(error)?;
        Ok(Self {
            id,
            generation,
            ui_request,
            decode_token: None,
            extension: None,
            stop: Some(cancel),
            panels,
            worker,
        })
    }
    pub fn with_decode(mut self, token: u64) -> Self {
        self.decode_token = Some(token);
        self
    }
    pub fn decode_token(&self) -> Option<u64> {
        self.decode_token
    }
    pub fn with_extension(mut self, job: crate::ExtensionJob) -> Self {
        self.extension = Some(job);
        self
    }
    pub fn extension(&self) -> Option<crate::ExtensionJob> {
        self.extension
    }
    pub fn collect(&mut self, out: &mut Vec<Update>, observer: bool) {
        if self.stop.is_none() {
            return;
        }
        for _ in 0..8 {
            let Ok(panel) = self.panels.try_recv() else {
                break;
            };
            out.push(Update {
                plugin: self.id.clone(),
                generation: self.generation.unwrap_or_default(),
                observer,
                panel,
            });
        }
    }
    pub fn cancel(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
    pub fn done(&self) -> bool {
        self.worker.is_finished()
    }
    pub fn join(self) -> Result<String, String> {
        let r = self
            .worker
            .join()
            .unwrap_or_else(|_| Err("插件工作线程异常".into()));
        if self.stop.is_none() {
            Err("已取消插件调用".into())
        } else {
            r
        }
    }
}
