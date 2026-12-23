//! The single `vibeke` binary (01 §1.1): TUI client, CLI, server, holder, hook shim, bridge.

use serde_json::{Value, json};
use std::path::PathBuf;
use vk_cli::client;
use vk_cli::{EXIT_NO_SERVER, EXIT_OK, EXIT_USAGE, Global};

mod account_cmd;
mod cloud_cmd;
mod codex_pane;
mod commands;
mod config_cmd;
mod debug;
mod doctor;
mod idle;
mod integration;
mod keychain_cmd;
mod remote;
mod sandbox_bundle;
mod setup;
mod state_backup;
mod update;

pub use remote::specs as remote_specs;

const HELP: &str = "vibeke — a terminal workspace for supervising coding agents

usage:
  vibeke                          attach the TUI (spawns the server if needed)
  vibeke attach [--session s] [--readonly]   --readonly: watch without input or changes
  vibeke session list|new|stop|rename       sessions in the runtime dir
  vibeke ssh <host>               attach to a remote machine over SSH (installs vibeke there)
  vibeke attach-file <path> [--pane [machine/]pane]   copy a file/dir into the pane's inbox and paste its path
  vibeke <noun> <verb> [args]     API commands (vibeke <noun> for help)
  vibeke notify <title> [body]    notification from a pane or script
  vibeke search <query>           search live and archived scrollback
  vibeke focus <pane|url>         focus a pane in the active client (vibeke://focus?…)
  vibeke layout export|apply|list declarative layouts ([layouts.<name>] in config)
  vibeke import herdr [--config] [--session] [--dry-run]
  vibeke setup [--yes] [--dry-run] [--install …] onboarding: terminal check, integrations, notifications, theme, config
  vibeke trust [path] [--yes] [--check]   review and trust a repo's .vibeke/ (repo-local config)
  vibeke plugin list|install|link|trust|enable|disable|action|logs   Herdr-compatible plugins (partial)
  vibeke compat herdr <args>      Herdr CLI shim against Vibeke (partial); compat install-shim|status
  vibeke integration install|status|uninstall|doctor|capabilities|update|pin|unpin <harness|all> [--mcp] [--sources]
  vibeke name [@name] [--pane p] [--clear]   give a pane a mention name so other panes can message it
  vibeke msg @name… <text|->|reply <id> <text>|done <id>|inbox|list   send, answer and read messages between agents by name or @pane:p12
  vibeke mcp                      stdio MCP server (previews + headless browser) for agent harnesses
  vibeke browser open|navigate|click|type|press|eval|screenshot|snapshot|console|network|close|list|install
  vibeke doctor [--rebuild-index|--list-backups|--restore-backup NAME] diagnose install, sockets, integrations, terminal, remote; rebuild the scrollback index or restore a pre-migration state backup offline
  vibeke doctor terminal         probe the host terminal: a pass/warn row per feature (03 §6.1)
  vibeke forget --pane p|--workspace w|--before t|--all [--yes] [--dry-run]   delete archived scrollback
  vibeke update [--check] [--version VERSION]   fetch a signed stable release and restart the local session
  vibeke update --rollback | --from PATH | --cached   restore or install an offline artifact
  vibeke server [start|stop|status|restart [--binary PATH]|reload-config]
  vibeke config path|get|set|validate|reload|default|edit|reset-keys
  vibeke shell-integration zsh|bash|fish   OSC 133/7 prompt marks: eval \"$(vibeke shell-integration zsh)\"
  vibeke events tail [--types t] [--after-seq N] [--follow]
  vibeke completion bash|zsh|fish|nu|powershell
  vibeke gateway run|on|off|logs|pair|share|devices|invites|revoke|peer|status   reach this host from phone/desktop apps (E2E via a relay)
  vibeke relay --public-url URL [--app-dir DIR]         run a self-hosted relay
  vibeke login [--server URL] [--no-browser] | logout | whoami   the account a hosted relay requires
  vibeke api call <method> [json]
  vibeke --skill | --default-config | --version

global flags: --session NAME  --machine LABEL  --socket PATH  --json  --pretty  --quiet  --no-spawn  --timeout MS
              --config-override KEY=VALUE (repeatable; also VIBEKE_CONFIG_OVERRIDE=\"k=v;k=v\")
nouns: ";

fn parse_global(args: &mut Vec<String>) -> Result<Global, String> {
    let mut g = Global {
        session: std::env::var("VIBEKE_SESSION").unwrap_or_else(|_| "default".into()),
        ..Default::default()
    };
    // `vibeke import herdr --session` uses `--session` as a plain flag (08 §12).
    let importing = args.first().map(String::as_str) == Some("import");
    // The in-box bundle commands (spec 17 §7) take `--session` and arbitrary `--resume-arg`
    // values of their own and never talk to a server: no global flags.
    if args.first().map(String::as_str) == Some("sandbox")
        && matches!(
            args.get(1).map(String::as_str),
            Some("export-bundle" | "import-bundle")
        )
    {
        return Ok(g);
    }
    let mut i = 0;
    while i < args.len() {
        let take = |args: &mut Vec<String>, i: usize| -> Result<String, String> {
            if i + 1 >= args.len() {
                return Err(format!("{} needs a value", args[i]));
            }
            let v = args.remove(i + 1);
            args.remove(i);
            Ok(v)
        };
        match args[i].as_str() {
            "--session" if importing => i += 1,
            "--session" => g.session = take(args, i)?,
            "--machine" => g.machine = Some(take(args, i)?),
            "--socket" => g.socket = Some(PathBuf::from(take(args, i)?)),
            "--timeout" => g.timeout_ms = take(args, i)?.parse().ok(),
            // Per-invocation config layer (08 §11, `vk_config::layers`).
            "--config-override" => {
                let (k, v) = vk_config::layers::parse_override(&take(args, i)?)?;
                vk_config::layers::add_cli_override(&k, v);
            }
            a if a.starts_with("--config-override=") => {
                let (k, v) = vk_config::layers::parse_override(&a["--config-override=".len()..])?;
                vk_config::layers::add_cli_override(&k, v);
                args.remove(i);
            }
            "--json" => {
                g.json = Some(true);
                args.remove(i);
            }
            "--pretty" => {
                g.json = Some(false);
                args.remove(i);
            }
            "--quiet" | "-q" => {
                g.quiet = true;
                args.remove(i);
            }
            "--no-spawn" => {
                g.no_spawn = true;
                args.remove(i);
            }
            "--" => break,
            // `vibeke compat herdr …` hands the rest to the Herdr shim verbatim: Herdr's own
            // global `--session` is the shim's to interpret (07 §8.2).
            "compat" if args.get(i + 1).map(String::as_str) == Some("herdr") => break,
            _ => i += 1,
        }
    }
    Ok(g)
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "codex-pane") {
        let result = codex_pane::run(&args[1..]);
        if let Err(e) = result {
            eprintln!("vibeke codex: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    // The holder must fork before any threads exist.
    if args.first().map(String::as_str) == Some("hold") {
        let get = |k: &str| {
            args.iter()
                .position(|a| a == k)
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from)
        };
        let Some(spec) = get("--spec") else {
            eprintln!("vibeke hold --spec FILE [--log FILE]");
            std::process::exit(EXIT_USAGE);
        };
        let r = vk_hold::main_daemon(&spec, get("--log").as_deref());
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    // Plugin output capture helper (07 §7.7): sync, no runtime.
    if args.first().map(String::as_str) == Some("compat")
        && args.get(1).map(String::as_str) == Some("plugin-output")
    {
        std::process::exit(vk_server::compat::capture::main(&args[2..]));
    }
    if args.first().map(String::as_str) == Some("debug")
        && args.get(1).map(String::as_str) == Some("ptyshot")
    {
        std::process::exit(debug::ptyshot(&args[2..]));
    }
    if args.first().map(String::as_str) == Some("debug")
        && args.get(1).map(String::as_str) == Some("api-schema")
    {
        std::process::exit(debug::api_schema(&args[2..]));
    }
    if args.first().map(String::as_str) == Some("debug")
        && args.get(1).map(String::as_str) == Some("idle")
    {
        std::process::exit(idle::idle(&args[2..]));
    }
    // Sandbox launch helpers (13): exec-only, no runtime, must not spawn threads first.
    if args.first().map(String::as_str) == Some("sandbox")
        && matches!(
            args.get(1).map(String::as_str),
            Some("exec" | "bwrap" | "inner" | "box-init")
        )
    {
        std::process::exit(vk_sandbox::exec::main(&args[1..]));
    }
    // Cloud exec (17 §3.2): its own flags and runtime; `--fake-daemon` forks, so no threads yet.
    if args.first().map(String::as_str) == Some("cloud")
        && args.get(1).map(String::as_str) == Some("exec")
    {
        std::process::exit(vk_cloud::exec_cli::run(&args[2..]));
    }
    if args.first().map(String::as_str) == Some("debug")
        && args.get(1).map(String::as_str) == Some("fake-chromium")
    {
        std::process::exit(debug::fake_chromium(&args[2..]));
    }
    if args.first().map(String::as_str) == Some("hook") {
        // Sync, no runtime: must stay within the hook latency budget (04 §7.5).
        std::process::exit(commands::hook(&args[1..]));
    }
    // Phone/desktop gateway and relay (spec 16): their own CLIs, own flags, own runtime.
    if matches!(args.first().map(String::as_str), Some("gateway" | "relay")) {
        let which = args.remove(0);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let r = rt.block_on(async {
            if which == "gateway" {
                vk_gateway::cli::run_as("vibeke gateway", args).await
            } else {
                vk_relay::cli::run_as("vibeke relay", args).await
            }
        });
        if let Err(e) = r {
            eprintln!("vibeke {which}: {e:#}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    if args.first().map(String::as_str) == Some("acp-host") {
        // Runs in the pane: drives an ACP agent over stdio (04 §6.6). Sync, no runtime.
        std::process::exit(vk_server::agents::acp::host_main(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("codex-mux") {
        // A shared headless Codex app-server's relay or mux (04 §6.2). Sync, no runtime.
        std::process::exit(vk_server::agents::headless::codex_mux::main(&args[1..]));
    }
    // Invoked as `herdr` (the private plugin launcher or `vibeke compat install-shim`): the
    // Herdr-compatible CLI shim, never a real Herdr (07 §8.2).
    if std::env::args().next().is_some_and(|a| {
        std::path::Path::new(&a)
            .file_name()
            .is_some_and(|n| n == "herdr")
    }) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        std::process::exit(rt.block_on(async move {
            let g = Global {
                session: std::env::var("VIBEKE_SESSION").unwrap_or_else(|_| "default".into()),
                json: Some(true),
                ..Default::default()
            };
            match commands::herdr_integration(&g, &args).await {
                Some(code) => code,
                None => vk_cli::compat::herdr_main(args).await,
            }
        }));
    }
    let probe_global_flags: Vec<_> = args
        .iter()
        .filter(|arg| {
            matches!(
                arg.as_str(),
                "--session"
                    | "--machine"
                    | "--socket"
                    | "--timeout"
                    | "--quiet"
                    | "-q"
                    | "--no-spawn"
                    | "--config-override"
            ) || arg.starts_with("--config-override=")
        })
        .map(|arg| arg.split('=').next().unwrap().to_owned())
        .collect();
    let g = match parse_global(&mut args) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(EXIT_USAGE);
        }
    };
    // Isolated native TUI probe: parse --json globally, then fork its PTY before starting
    // any runtime threads. This command always uses its own server and configuration.
    if args.first().map(String::as_str) == Some("debug")
        && args.get(1).map(String::as_str) == Some("tui-latency")
    {
        if !probe_global_flags.is_empty() {
            eprintln!(
                "debug tui-latency uses an isolated session and does not accept {}",
                probe_global_flags.join(", ")
            );
            std::process::exit(EXIT_USAGE);
        }
        std::process::exit(idle::tui_latency(&args[2..], g.json.unwrap_or(false)));
    }
    if let Err(e) = export_config_overrides() {
        eprintln!("{e}");
        std::process::exit(EXIT_USAGE);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("tokio runtime");
    let code = rt.block_on(dispatch(g, args));
    rt.shutdown_timeout(std::time::Duration::from_millis(100));
    std::process::exit(code);
}

/// Validate the CLI config layer and hand it to child processes (a server this command starts
/// inherits it). Runs before any thread exists.
fn export_config_overrides() -> Result<(), String> {
    if vk_config::layers::cli_overrides().is_empty() {
        return Ok(());
    }
    if let Err(e) = vk_config::Config::load(vk_config::config_path()) {
        return Err(format!("config override rejected: {e}"));
    }
    // SAFETY: called from `main` before the runtime or any other thread is started.
    unsafe {
        std::env::set_var(
            vk_config::layers::CONFIG_OVERRIDE_ENV,
            vk_config::layers::cli_overrides_env(),
        )
    };
    Ok(())
}

async fn dispatch(g: Global, args: Vec<String>) -> i32 {
    let mut g = g;
    let mut args = args;
    // `vibeke search <q>` = `vibeke search query <q>` (07 §5.3).
    if args.first().map(String::as_str) == Some("search")
        && args.len() > 1
        && !matches!(args[1].as_str(), "query" | "--help" | "-h")
    {
        args.insert(1, "query".into());
    }
    // `vibeke focus <pane | vibeke://focus?session=…&pane=…>` (08 §7.1 click-to-focus): routes
    // to the URL's session, focuses in the most recently active client and raises its terminal.
    if args.first().map(String::as_str) == Some("focus") {
        if let Some((Some(sess), _)) = args
            .get(1)
            .and_then(|u| vk_server::notify::parse_focus_url(u))
        {
            g.session = sess;
        }
        args.splice(0..1, ["client".to_string(), "focus".to_string()]);
    }
    let first = args.first().map(String::as_str);
    match first {
        None | Some("attach") => commands::attach(&g, &args).await,
        Some("--help" | "-h" | "help") => {
            println!("{HELP}{}", vk_cli::nouns().join(" "));
            EXIT_OK
        }
        Some("--version" | "-V" | "version") => {
            println!("vibeke {}", vk_proto::VERSION);
            EXIT_OK
        }
        // Read-only compatibility probe used before switching to an older installation.
        Some("--internal-schema-version") if args.len() == 1 => {
            println!("{}", vk_store::SCHEMA_VERSION);
            EXIT_OK
        }
        Some("--skill") => {
            print!("{}", vk_agents::SKILL);
            EXIT_OK
        }
        Some("--default-config") => {
            print!("{}", vk_config::default_config_toml());
            EXIT_OK
        }
        Some("server") => commands::server(&g, &args[1..]).await,
        Some(cmd @ ("login" | "logout" | "whoami")) => account_cmd::run(cmd, &args[1..]).await,
        Some("bridge") => commands::bridge(&g, &args[1..]).await,
        Some("sandbox") if args.get(1).map(String::as_str) == Some("bridge") => {
            remote::box_bridge(&args[2..]).await
        }
        // Cloud moves (spec 17 §7): run inside the box, no server.
        Some("sandbox") if args.get(1).map(String::as_str) == Some("export-bundle") => {
            sandbox_bundle::export_bundle(&args[2..]).await
        }
        Some("sandbox") if args.get(1).map(String::as_str) == Some("import-bundle") => {
            sandbox_bundle::import_bundle(&args[2..]).await
        }
        Some("sandbox") if args.get(1).map(String::as_str) == Some("shell") => {
            let params = match vk_cli::build_params(&["task"], &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::SANDBOX_SHELL_USAGE);
                    return EXIT_USAGE;
                }
            };
            with_client(&g, |mut c| async move {
                vk_cli::sandbox_shell(&mut c, params).await
            })
            .await
        }
        Some("ssh") => commands::ssh(&g, &args[1..]).await,
        Some("notify") => commands::notify(&g, &args[1..]).await,
        Some("import") => commands::import(&g, &args[1..]).await,
        Some("plugin") => vk_cli::compat::plugin_cmd(&g, &args[1..]).await,
        Some("compat") => {
            let integration = match args.get(1).map(String::as_str) {
                Some("herdr") => commands::herdr_integration(&g, &args[2..]).await,
                _ => None,
            };
            match integration {
                Some(code) => code,
                None => vk_cli::compat::compat_cmd(&g, &args[1..]).await,
            }
        }
        Some("integration") => commands::integration(&g, &args[1..]).await,
        Some("doctor") => commands::doctor(&g, &args[1..]).await,
        Some("security") if args.get(1).map(String::as_str) == Some("keychain") => {
            keychain_cmd::run(&args[2..])
        }
        Some("forget") => {
            let params = match vk_cli::build_params(&[], &args[1..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::FORGET_USAGE);
                    return EXIT_USAGE;
                }
            };
            let gr = &g;
            with_client(gr, |mut c| async move {
                vk_cli::forget(&mut c, gr, params).await
            })
            .await
        }
        Some("update") => commands::update(&g, &args[1..]).await,
        // `config get|set|reload` are API calls (07 §2.14); path|validate|default stay local.
        Some("config")
            if !matches!(
                args.get(1).map(String::as_str),
                Some("get" | "set" | "reload")
            ) =>
        {
            commands::config(&g, &args[1..])
        }
        Some("msg") => {
            let gr = &g;
            let rest = &args[1..];
            with_client(gr, |mut c| async move {
                vk_cli::verbs::msg(&mut c, gr, rest).await
            })
            .await
        }
        Some("name") => {
            let gr = &g;
            let rest = &args[1..];
            with_client(gr, |mut c| async move {
                vk_cli::verbs::name(&mut c, gr, rest).await
            })
            .await
        }
        Some("completion") => vk_cli::verbs::completion(&args[1..]),
        Some("shell-integration") => vk_cli::shell_integration::run(&args[1..]),
        Some("events") if args.get(1).map(String::as_str) == Some("tail") => {
            let gr = &g;
            let rest = &args[2..];
            with_client(gr, |mut c| async move {
                vk_cli::verbs::events_tail(&mut c, gr, rest).await
            })
            .await
        }
        // `vibeke handoff redeem <link>` outside panes pairs this host directly, as
        // `vibeke gateway peer add <link>` does (inside a pane it asks through auth.approve).
        Some("handoff")
            if args.get(1).map(String::as_str) == Some("redeem") && !vk_cli::handoff::in_pane() =>
        {
            match vk_cli::handoff::redeem_as_peer_add(&args[1..]) {
                Some(peer_add) => match vk_gateway::cli::run_as("vibeke gateway", peer_add).await {
                    Ok(()) => EXIT_OK,
                    Err(e) => {
                        eprintln!("vibeke handoff redeem: {e:#}");
                        1
                    }
                },
                None => {
                    eprintln!("{}", vk_cli::handoff::USAGE);
                    EXIT_USAGE
                }
            }
        }
        // `vibeke share watch|review|list|revoke` over the gateway bridge (spec 20 §5.2).
        Some("share") => {
            let gr = &g;
            let rest = &args[1..];
            with_client(gr, |mut c| async move {
                vk_cli::share::run_share(&mut c, gr, rest).await
            })
            .await
        }
        // Receiving handoffs (16 §15.2): `vibeke handoff incoming|accept|decline|resume|prefs`,
        // and inside a pane `send|cancel|redeem` through auth.approve.
        Some("handoff") if vk_cli::handoff::handles(args.get(1).map(String::as_str)) => {
            let gr = &g;
            let rest = &args[1..];
            with_client(gr, |mut c| async move {
                vk_cli::handoff::run(&mut c, gr, rest).await
            })
            .await
        }
        // `vibeke cloud login|send|bring-back` need the terminal (spec 17 §8). The other cloud
        // verbs are plain API commands (`vk_cli::COMMANDS`); `cloud exec` is dispatched elsewhere.
        Some("cloud") if cloud_cmd::handles(args.get(1).map(String::as_str)) => {
            cloud_cmd::run(&g, &args[1..]).await
        }
        Some("keys") => commands::keys(&g, &args[1..]),
        Some("setup") => setup::setup(&args[1..]),
        Some("trust") => setup::trust(&g, &args[1..]).await,
        Some("machine") => remote::machine(&g, &args[1..]).await,
        Some("attach-file") => remote::attach_file(&g, &args[1..]).await,
        Some("agent")
            if args.get(1).map(String::as_str) == Some("list")
                && args.iter().any(|a| a == "--all-machines") =>
        {
            remote::agent_list_all(&g, &args[2..]).await
        }
        Some("mcp") => mcp(&g).await,
        Some("browser") if args.get(1).map(String::as_str) == Some("install") => {
            let params = match vk_cli::build_params(&[], &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::noun_help("browser"));
                    return EXIT_USAGE;
                }
            };
            let gr = &g;
            with_client(gr, |mut c| async move {
                vk_cli::browser_install(&mut c, gr, params).await
            })
            .await
        }
        // `browser console --pane <browser pane> [--follow]`: a browser pane's console split
        // feed (06 B3.2); `browser console <session>` stays the agent browser's method.
        Some("browser")
            if args.get(1).map(String::as_str) == Some("console")
                && args[2..]
                    .iter()
                    .any(|a| a == "--pane" || a.starts_with("--pane=")) =>
        {
            let params = match vk_cli::build_params(&[], &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::noun_help("browser"));
                    return EXIT_USAGE;
                }
            };
            let gr = &g;
            with_client(gr, |mut c| async move {
                vk_cli::browser_console::run(&mut c, gr, params).await
            })
            .await
        }
        // `browser annotations --pane <browser pane> --edit`: the interactive notes panel the
        // notes split runs; without `--edit` it is the plain `browser.annotations` call.
        Some("browser")
            if args.get(1).map(String::as_str) == Some("annotations")
                && args[2..].iter().any(|a| a == "--edit")
                && args[2..]
                    .iter()
                    .any(|a| a == "--pane" || a.starts_with("--pane=")) =>
        {
            let params = match vk_cli::build_params(&[], &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::noun_help("browser"));
                    return EXIT_USAGE;
                }
            };
            let gr = &g;
            with_client(gr, |mut c| async move {
                vk_cli::browser_annotate::run(&mut c, gr, params).await
            })
            .await
        }
        // `vibeke preview trust-ca [--install]`: local only (no server): prints how to trust the
        // preview CA; `--install` (macOS) asks for a typed confirmation first.
        Some("preview") if args.get(1).map(String::as_str) == Some("trust-ca") => {
            vk_server::preview_ca::run(&args[2..])
        }
        Some("preview") if args.get(1).map(String::as_str) == Some("show") => {
            let params = match vk_cli::build_params(&["preview"], &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::noun_help("preview"));
                    return EXIT_USAGE;
                }
            };
            // `devbox/v4`: the screenshots live on that machine.
            let mut g = g;
            if g.machine.is_none()
                && let Some((m, _)) = params["preview"].as_str().and_then(|h| h.split_once('/'))
            {
                g.machine = Some(m.to_string());
            }
            let gr = &g;
            with_client(gr, |mut c| async move {
                vk_cli::preview_show(&mut c, gr, params).await
            })
            .await
        }
        Some("screenshot") if args.get(1).map(String::as_str) == Some("add") => {
            let gr = &g;
            let rest = &args[2..];
            with_client(gr, |mut c| async move {
                vk_cli::verbs::screenshot_add(&mut c, gr, rest).await
            })
            .await
        }
        Some("screenshot") if args.get(1).map(String::as_str) == Some("code-state") => {
            vk_cli::code_state(&args[2..])
        }
        Some("debug") if args.get(1).map(String::as_str) == Some("latency") => {
            debug::latency(&g, &args[2..]).await
        }
        Some("debug") if args.get(1).map(String::as_str) == Some("bandwidth") => {
            debug::bandwidth(&g, &args[2..]).await
        }
        Some("debug") if args.get(1).map(String::as_str) == Some("bundle") => {
            debug::bundle(&g, &args[2..]).await
        }
        Some("api") if args.get(1).map(String::as_str) == Some("call") => {
            let Some(method) = args.get(2) else {
                eprintln!("vibeke api call <method> [json]");
                return EXIT_USAGE;
            };
            let params: Value = match args.get(3).map(|s| serde_json::from_str(s)) {
                Some(Ok(v)) => v,
                Some(Err(e)) => {
                    eprintln!("invalid json: {e}");
                    return EXIT_USAGE;
                }
                None => json!({}),
            };
            {
                let gr = &g;
                with_client(gr, |mut c| async move {
                    vk_cli::run_api(&mut c, gr, method, params).await
                })
                .await
            }
        }
        Some(noun) => {
            let Some(verb) = args.get(1) else {
                if vk_cli::nouns().contains(&noun) {
                    print!("{}", vk_cli::noun_help(noun));
                    return EXIT_OK;
                }
                eprintln!("unknown command `{noun}`; see vibeke --help");
                return EXIT_USAGE;
            };
            let Some((method, positional)) = vk_cli::lookup(noun, verb) else {
                eprintln!(
                    "unknown command `{noun} {verb}`\n{}",
                    vk_cli::noun_help(noun)
                );
                return EXIT_USAGE;
            };
            let mut params = match vk_cli::build_params(positional, &args[2..]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}\n{}", vk_cli::noun_help(noun));
                    return EXIT_USAGE;
                }
            };
            vk_cli::preset(noun, verb, &mut params);
            let mut g = g;
            if vk_cli::runs_on_viewing_machine(method)
                && let Some(m) = g.machine.take()
                && let Some(o) = params.as_object_mut()
            {
                o.entry("machine").or_insert(json!(m));
            }
            {
                let gr = &g;
                with_client(gr, |mut c| async move {
                    vk_cli::run_api(&mut c, gr, method, params).await
                })
                .await
            }
        }
    }
}

pub type AnyStream = Box<dyn vk_remote::mux::Stream>;

/// `vibeke mcp`: MCP over stdio, forwarding to this pane's server (06 B7). Reconnects once if
/// the server restarts. Nothing but JSON-RPC may go to stdout.
async fn mcp(g: &Global) -> i32 {
    let session = g.session.clone();
    let socket = client::socket_path(&g.session, g.socket.as_deref());
    let no_spawn = g.no_spawn;
    let mut backend = vk_cli::mcp::Reconnecting::new(move || {
        let (session, socket) = (session.clone(), socket.clone());
        Box::pin(async move {
            let s = client::connect_or_spawn(&session, &socket, no_spawn).await?;
            Ok(client::Client::new(s))
        })
            as vk_cli::mcp::BoxFuture<
                'static,
                anyhow::Result<client::Client<tokio::net::UnixStream>>,
            >
    });
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    match vk_cli::mcp::serve(stdin, tokio::io::stdout(), &mut backend).await {
        Ok(()) => EXIT_OK,
        Err(e) => {
            eprintln!("vibeke mcp: {e:#}");
            vk_cli::EXIT_API
        }
    }
}

/// Connect to the session's server (spawning it unless --no-spawn) and run `f`. With
/// `--machine`, the connection is a channel to that machine's server — never a local fallback
/// (06 A6).
pub async fn with_client<F, Fut>(g: &Global, f: F) -> i32
where
    F: FnOnce(client::Client<AnyStream>) -> Fut,
    Fut: std::future::Future<Output = i32>,
{
    if let Some(m) = &g.machine {
        return match tokio::time::timeout(
            std::time::Duration::from_secs(20),
            remote::machine_stream(g, m),
        )
        .await
        {
            Ok(Ok(s)) => f(client::Client::new(Box::new(s) as AnyStream)).await,
            Ok(Err(e)) => {
                eprintln!(
                    "{}",
                    json!({"error": {"kind": "remote_unavailable", "message": format!("{e:#}"), "details": {"machine": m}, "retryable": true}})
                );
                vk_cli::EXIT_API
            }
            Err(_) => {
                eprintln!(
                    "{}",
                    json!({"error": {"kind": "remote_unavailable", "message": format!("machine {m} offline"), "details": {"machine": m}, "retryable": true}})
                );
                vk_cli::EXIT_API
            }
        };
    }
    let socket = client::socket_path(&g.session, g.socket.as_deref());
    match client::connect_or_spawn(&g.session, &socket, g.no_spawn).await {
        Ok(s) => f(client::Client::new(Box::new(s) as AnyStream)).await,
        Err(e) => {
            eprintln!(
                "{}",
                json!({"error": {"kind": "server_unavailable", "message": format!("{e:#}")}})
            );
            EXIT_NO_SERVER
        }
    }
}
