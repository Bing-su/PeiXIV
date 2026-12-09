mod diagnostics;
mod launch;
mod view;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::{AppContext, AsyncApp, Context, PathPromptOptions, TaskExt, WeakEntity};
use launch::Launch;

use crate::{
    client::{self, Client, Process},
    runtime::Bundle,
};

const CAN_LOAD: bool = cfg!(all(windows, target_arch = "x86_64"));

#[derive(Default)]
pub(crate) struct Launcher {
    discovery: Option<miette::Result<Vec<Client>>>,
    selected_dir: Option<PathBuf>,
    selected_process: Option<Process>,
    picker_failed: bool,
    bundle: Option<miette::Result<Bundle>>,
    launch: Launch,
    diagnostic_export: diagnostics::Export,
}

impl Launcher {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let bundle = cx.background_spawn(async { Bundle::discover() }).await;
            this.update(cx, |view, cx| {
                view.bundle = Some(bundle);
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
        cx.spawn(poll).detach();
        Self::default()
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        self.picker_failed = false;
        cx.notify();
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("FFXIV 설치 폴더 선택".into()),
        });
        cx.spawn(async move |this, cx| {
            let selection = match result.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |view, cx| match selection {
                Ok(Some(path)) => view.set_folder(Some(path), cx),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "could not open game folder picker");
                    view.picker_failed = true;
                    cx.notify();
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn set_folder(&mut self, selection: Option<PathBuf>, cx: &mut Context<Self>) {
        self.selected_dir = selection;
        self.selected_process = None;
        self.discovery = None;
        self.picker_failed = false;
        cx.notify();
    }

    fn clients(&self) -> &[Client] {
        match &self.discovery {
            Some(Ok(clients)) => clients,
            _ => &[],
        }
    }

    fn target(&self) -> Option<&Client> {
        match self.clients() {
            [client] => Some(client),
            clients => {
                let selected = self.selected_process?;
                clients
                    .iter()
                    .find(|client| client.process == Some(selected))
            }
        }
    }

    fn start_target(&self) -> Option<(&Client, &Bundle, Process)> {
        if !CAN_LOAD {
            return None;
        }
        let client = self.target()?;
        let process = client.process?;
        let bundle = self.bundle.as_ref()?.as_ref().ok()?;
        (bundle.build() == client.build).then_some((client, bundle, process))
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some((client, bundle, process)) = self.start_target() else {
            return;
        };
        let (client, bundle) = (client.clone(), bundle.clone());
        let Some(launch_logs) = self.launch.begin(process) else {
            return;
        };
        let register_logs = move |logs: &Path| {
            launch_logs.get_or_init(|| logs.to_owned());
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { bundle.start(&client, register_logs) })
                .await;
            if let Err(error) = &result {
                tracing::error!(error = %format_args!("{error:#}"), "Dalamud loader failed");
            }
            this.update(cx, |view, cx| {
                view.launch.finish(result);
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }
}

async fn poll(this: WeakEntity<Launcher>, cx: &mut AsyncApp) {
    while let Ok((selection, session)) = this.update(cx, |view, _| {
        (view.selected_dir.clone(), view.launch.session_to_poll())
    }) {
        let (selection, clients, status) = cx
            .background_spawn(async move {
                let watched = session.as_ref().map(|(process, _)| *process);
                let (running, game_exited) = client::running_clients(watched);
                let clients = client::discover(selection.as_deref(), running);
                let status = session.map(|(_, mut session)| {
                    let error = session
                        .poll(game_exited)
                        .err()
                        .map(|error| error.to_string());
                    (session, error)
                });
                (selection, clients, status)
            })
            .await;
        if this
            .update(cx, |view, cx| {
                if view.selected_dir == selection {
                    view.discovery = Some(clients);
                }
                if let Some((session, error)) = status {
                    view.launch.update_session(session, error);
                }
                cx.notify();
            })
            .is_err()
        {
            break;
        }
        cx.background_executor().timer(Duration::from_secs(2)).await;
    }
}
