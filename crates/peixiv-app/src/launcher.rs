mod diagnostics;
mod launch;
mod readiness;
mod settings;
mod view;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    client::{self, Client, Process},
    runtime::{self, Bundle, dotnet::Dotnet},
};
use gpui_kit::{
    AnyWindowHandle, AppContext, AsyncApp, Context, PathPromptOptions, TaskExt, WeakEntity, Window,
};
use launch::{Launch, LaunchState};
use readiness::Readiness;
use settings::{Change, Settings};

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    #[default]
    Home,
    Settings,
    Diagnostics,
}

const CAN_LOAD: bool = cfg!(all(windows, target_arch = "x86_64"));

#[derive(Default)]
pub(crate) struct Launcher {
    discovery: Option<miette::Result<Vec<Client>>>,
    page: Page,
    settings: Settings,
    close_after_save: Option<AnyWindowHandle>,
    dotnet: Dotnet,
    copy_feedback: Option<gpui_kit::Task<()>>,
    selected_process: Option<Process>,
    picker_failed: bool,
    bundle: Option<miette::Result<Bundle>>,
    launch: Launch,
    diagnostic_export: diagnostics::Export,
}

impl Launcher {
    pub(crate) fn new(window: &Window, cx: &mut Context<Self>) -> Self {
        let launcher = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            launcher
                .update(cx, |view, cx| {
                    let close = view.request_close(window);
                    cx.notify();
                    close
                })
                .unwrap_or(true)
        });
        cx.spawn(async move |this, cx| {
            let (bundle, logs) = cx
                .background_spawn(async { (Bundle::discover(), runtime::recent_logs()) })
                .await;
            let recent = logs.unwrap_or_else(|error| {
                tracing::warn!(%error, "could not locate recent logs");
                None
            });
            this.update(cx, |view, cx| {
                view.bundle = Some(bundle);
                view.launch.recent = recent;
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
        cx.spawn(poll).detach();
        let mut launcher = Self {
            settings: Settings::read(settings::directory()),
            ..Self::default()
        };
        launcher.check_dotnet(cx);
        launcher
    }

    fn check_dotnet(&mut self, cx: &mut Context<Self>) {
        self.copy_feedback = None;
        self.dotnet = Dotnet::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let status = cx.background_spawn(async { Dotnet::check() }).await;
            this.update(cx, |view, cx| {
                view.dotnet = status;
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn request_close(&mut self, window: &Window) -> bool {
        if self.settings.busy() {
            self.close_after_save = Some(window.window_handle());
            return false;
        }
        self.can_close_now()
    }

    fn can_close_now(&mut self) -> bool {
        if self.settings.has_save_error() {
            self.page = Page::Settings;
            return false;
        }
        true
    }

    fn update_settings(&mut self, change: Change, cx: &mut Context<Self>) {
        self.settings.queue(change);
        self.flush_settings(cx);
    }

    fn flush_settings(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(first) = self.settings.take_save() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Some(window) = drain_saves(first, this, cx).await {
                return window.update(cx, |_, window, _| window.remove_window());
            }
            Ok(())
        })
        .detach_and_log_err(cx);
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
        self.selected_process = None;
        self.discovery = None;
        self.picker_failed = false;
        self.update_settings(Change::Folder(selection), cx);
    }

    fn clients(&self) -> &[Client] {
        match &self.discovery {
            Some(Ok(clients)) => clients,
            _ => &[],
        }
    }

    fn target(&self) -> Option<&Client> {
        if self.settings.read_error.is_some() {
            return None;
        }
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

    fn start(&mut self, expected: Process, window: &Window, cx: &mut Context<Self>) {
        let Readiness::Ready(target) = self.readiness() else {
            return;
        };
        if target.process != expected {
            return;
        }
        let (client, bundle) = (target.client.clone(), target.bundle.clone());
        self.copy_feedback = None;
        let launch_logs = self.launch.begin(expected);
        let register_logs = move |logs: &Path| {
            launch_logs.get_or_init(|| logs.to_owned());
        };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { bundle.start(&client, register_logs) })
                .await;
            if let Err(error) = &result {
                tracing::error!(error = %format_args!("{error:#}"), "Dalamud loader failed");
            }
            let minimize = this.update(cx, |view, cx| {
                view.launch.finish(result);
                view.copy_feedback = None;
                cx.notify();
                view.settings.minimize && matches!(view.launch.state(), Some(LaunchState::Started))
            })?;
            if minimize {
                return cx.update(|window, _| window.minimize_window());
            }
            Ok(())
        })
        .detach_and_log_err(cx);
    }
}

async fn drain_saves(
    first: settings::Save,
    this: WeakEntity<Launcher>,
    cx: &mut AsyncApp,
) -> Option<AnyWindowHandle> {
    let mut next = Some(first);
    while let Some(save) = next {
        let (save, result) = cx
            .background_spawn(async move {
                let result = save.persist(settings::directory());
                (save, result)
            })
            .await;
        next = this
            .update(cx, |view, cx| {
                view.settings.finish(save, &result);
                cx.notify();
                view.settings.take_save()
            })
            .ok()?;
    }
    this.update(cx, |view, cx| {
        let window = view.close_after_save.take()?;
        let close = view.can_close_now();
        cx.notify();
        close.then_some(window)
    })
    .ok()
    .flatten()
}

async fn poll(this: WeakEntity<Launcher>, cx: &mut AsyncApp) {
    while let Ok(selection) = this.update(cx, |view, _| view.settings.folder.clone()) {
        let (selection, clients) = cx
            .background_spawn(async move {
                let clients = client::discover(selection.as_deref(), client::running_clients());
                (selection, clients)
            })
            .await;
        if this
            .update(cx, |view, cx| {
                if view.settings.folder == selection {
                    view.discovery = Some(clients);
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

#[test]
fn repeated_close_requests_never_discard_failed_writes() {
    for page in [Page::Home, Page::Diagnostics, Page::Settings] {
        let mut view = Launcher {
            page,
            ..Launcher::default()
        };
        assert!(view.can_close_now());
        view.settings
            .update(Err(miette::miette!("locked")), Change::Minimize(true))
            .unwrap_err();
        assert!(!view.can_close_now());
        assert!(view.page == Page::Settings);
        assert!(!view.can_close_now());
        assert!(view.settings.has_save_error());
        let dir = tempfile::tempdir().unwrap();
        view.settings.retry();
        let path = || Ok(dir.path().to_owned());
        view.settings.flush(path()).unwrap();
        assert!(Settings::read(path()).minimize);
        assert!(view.can_close_now());
    }
}
