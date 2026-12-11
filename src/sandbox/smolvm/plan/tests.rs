//! Tests for [`super::plan_launch`] and the invocations it builds.

use super::*;
use crate::config::ToolchainMode;
use crate::sandbox::smolvm::pack::{ContextSource, PackBuild, PackInput, PackToolchain, PackWhen};

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

pub(crate) fn claude_input(sandbox: &SandboxConfig) -> LaunchInput<'_> {
    LaunchInput {
        sandbox,
        agent: "claude",
        worktree: Path::new("/src/proj__worktrees/feat"),
        pane_cwd: Path::new("/src/proj__worktrees/feat"),
        command: "claude --dangerously-skip-permissions",
        machine: "wm-feat-42".into(),
        labels: vec![
            ("workmux".into(), "1".into()),
            ("wm-owner".into(), "7:99".into()),
        ],
        orphans: Vec::new(),
        user: GuestUser { uid: 501, gid: 20 },
        agent_config_dir: Some(PathBuf::from("/Users/me/.claude")),
        claude_config_dir: Some(PathBuf::from("/Users/me/.claude-sandbox-config")),
        rpc: Some(RpcEndpoint {
            host: "host.smolvm.internal".into(),
            port: 41234,
            token: "s3cret-token".into(),
        }),
        terminal_env: vec![("TERM".into(), "xterm-256color".into())],
        toolchain: DetectedToolchain::None,
        pack: pack_input(&[]),
        git: git_layout(),
        private_hosts: Vec::new(),
        confine_vmm: false,
        host_env: Vec::new(),
        github_tokens: Vec::new(),
        shims: None,
        extra_mounts: Vec::new(),
        git_identity: Vec::new(),
        dev_build: None,
    }
}

/// A linked worktree `feat` of `/src/proj`, without submodules.
pub(crate) fn git_layout() -> GitLayout {
    GitLayout {
        common_dir: PathBuf::from("/src/proj/.git"),
        writable: ["objects", "refs", "logs", "worktrees/feat"]
            .iter()
            .map(|child| Path::new("/src/proj/.git").join(child))
            .collect(),
    }
}

/// The project's pack index holding `present`.
pub(crate) fn pack_input(present: &[&str]) -> PackInput {
    PackInput {
        prefix: "wm-pack-proj-0a1b2c3d".into(),
        dir: PathBuf::from("/state/smolvm-packs/0a1b2c3d4e5f6a7b"),
        present: present.iter().map(|p| p.to_string()).collect(),
        base_labels: vec![
            ("workmux".into(), "1".into()),
            ("wm-agent".into(), "pack".into()),
        ],
        toolchain: PackToolchain::none(),
        workmux_version: "9.9.9".into(),
        smolvm_version: "smolvm 1.36.1".into(),
        local_images: Default::default(),
    }
}

/// The pack a launch with `sandbox` would use, built or not.
fn pack_name(sandbox: &SandboxConfig) -> String {
    plan_launch(&claude_input(sandbox)).unwrap().pack.build.name
}

fn prepare_kinds(plan: &LaunchPlan) -> Vec<StepKind> {
    plan.prepare.iter().map(|step| step.kind).collect()
}

/// Whether `args` holds `pair` as adjacent arguments.
fn has_pair(args: &[String], pair: [&str; 2]) -> bool {
    args.windows(2).any(|w| w == pair)
}

#[test]
fn test_a_claude_pane_creates_starts_execs_and_deletes_its_machine() {
    let sandbox = SandboxConfig::default();
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    let pack = &plan.pack.build.name;

    assert_eq!(plan.machine, "wm-feat-42");
    // The pack adds the guest user's passwd entry (see its "add the guest
    // user" step), so a pane runs no exec of its own before the agent's.
    assert_eq!(
        prepare_kinds(&plan),
        [StepKind::CreateMachine, StepKind::StartMachine]
    );
    let create = &plan.prepare[0].invocation.args;
    assert_eq!(
        create[..4],
        strings(&["machine", "create", "--name", "wm-feat-42"])
    );
    for label in ["workmux=1", "wm-owner=7:99", &format!("wm-pack={pack}")] {
        assert!(has_pair(create, ["--label", label]), "{label}: {create:?}");
    }
    let sidecar = format!("/state/smolvm-packs/0a1b2c3d4e5f6a7b/{pack}.smolmachine");
    assert!(has_pair(create, ["--from", &sidecar]), "{create:?}");
    assert_eq!(
        mounts(&plan),
        [
            "/src/proj__worktrees/feat:/src/proj__worktrees/feat",
            "/src/proj/.git:/src/proj/.git:ro",
            "/src/proj/.git/objects:/src/proj/.git/objects",
            "/src/proj/.git/refs:/src/proj/.git/refs",
            "/src/proj/.git/logs:/src/proj/.git/logs",
            "/src/proj/.git/worktrees/feat:/src/proj/.git/worktrees/feat",
            "/Users/me/.claude:/tmp/.claude",
            "/Users/me/.claude-sandbox-config:/tmp/.claude-sandbox-config",
        ]
    );
    assert_eq!(
        plan.prepare[1].invocation.args,
        strings(&["machine", "start", "--name", "wm-feat-42"])
    );

    let exec = &plan.exec.args;
    assert_eq!(
        exec[..4],
        strings(&["machine", "exec", "--name", "wm-feat-42"])
    );
    assert!(exec.contains(&"-it".to_string()), "{exec:?}");
    assert!(has_pair(exec, ["-u", "501:20"]), "{exec:?}");
    assert!(
        has_pair(exec, ["-w", "/src/proj__worktrees/feat"]),
        "{exec:?}"
    );
    assert_eq!(exec_env(&plan, "HOME").as_deref(), Some("/tmp"));
    assert_eq!(
        exec_env(&plan, "PATH").as_deref(),
        Some("/tmp/.local/bin:/usr/local/bin:/usr/bin:/bin")
    );
    assert_eq!(exec_env(&plan, "WM_SANDBOX_GUEST").as_deref(), Some("1"));
    assert_eq!(
        exec_env(&plan, "WM_RPC_HOST").as_deref(),
        Some("host.smolvm.internal")
    );
    assert_eq!(exec_env(&plan, "WM_RPC_PORT").as_deref(), Some("41234"));
    assert_eq!(exec_env(&plan, "TERM").as_deref(), Some("xterm-256color"));
    let script = exec.last().unwrap();
    assert_eq!(
        exec[exec.len() - 4..exec.len() - 1],
        strings(&["--", "sh", "-c"])
    );
    assert!(
        script.starts_with("ln -sf /tmp/.claude-sandbox-config/claude.json /tmp/.claude.json;"),
        "{script}"
    );
    assert!(
        script.ends_with("claude --dangerously-skip-permissions"),
        "{script}"
    );
    assert!(hot_mounts(&plan).is_empty(), "no shims, no hot mounts");

    assert_eq!(
        plan.delete.args,
        strings(&["machine", "delete", "--name", "wm-feat-42", "-f"])
    );
}

fn hot_mounts(plan: &LaunchPlan) -> Vec<Vec<String>> {
    plan.prepare
        .iter()
        .filter(|step| step.kind == StepKind::MountDirectory)
        .map(|step| step.invocation.args.clone())
        .collect()
}

fn exec_env(plan: &LaunchPlan, name: &str) -> Option<String> {
    plan.exec
        .args
        .windows(2)
        .filter(|pair| pair[0] == "-e")
        .find_map(|pair| pair[1].strip_prefix(&format!("{name}=")).map(String::from))
}

#[test]
fn test_shims_are_mounted_read_only_once_the_machine_runs_and_lead_path() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.shims = Some(PathBuf::from("/cache/workmux/shims/shims-x/shims/bin"));
    let plan = plan_launch(&input).unwrap();

    assert_eq!(
        prepare_kinds(&plan),
        [
            StepKind::CreateMachine,
            StepKind::StartMachine,
            StepKind::MountDirectory
        ]
    );
    let added = hot_mounts(&plan);
    assert_eq!(
        added[0][..5],
        strings(&["machine", "mount", "add", "--name", "wm-feat-42"])
    );
    assert!(
        has_pair(
            &added[0],
            [
                "-v",
                "/cache/workmux/shims/shims-x/shims/bin:/tmp/.workmux-shims/bin:ro"
            ]
        ),
        "{added:?}"
    );
    assert_eq!(mounts(&plan).len(), 8, "shims aren't a boot mount");
    assert_eq!(
        exec_env(&plan, "PATH").unwrap(),
        "/tmp/.workmux-shims/bin:/tmp/.local/bin:/usr/local/bin:/usr/bin:/bin"
    );
}

#[test]
fn test_a_dev_build_is_mounted_read_only_ahead_of_the_images_workmux_on_path() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.shims = Some(PathBuf::from("/cache/shims/bin"));
    input.dev_build = Some(PathBuf::from("/state/workmux/smolvm-dev/bin"));
    let plan = plan_launch(&input).unwrap();

    let added: Vec<_> = hot_mounts(&plan)
        .into_iter()
        .map(|args| args.last().unwrap().clone())
        .collect();
    assert_eq!(
        added,
        [
            "/cache/shims/bin:/tmp/.workmux-shims/bin:ro",
            "/state/workmux/smolvm-dev/bin:/tmp/.workmux-dev/bin:ro",
        ]
    );
    assert_eq!(mounts(&plan).len(), 8, "the dev build isn't a boot mount");
    assert_eq!(
        exec_env(&plan, "PATH").unwrap(),
        "/tmp/.workmux-shims/bin:/tmp/.workmux-dev/bin:\
             /tmp/.local/bin:/usr/local/bin:/usr/bin:/bin"
    );
}

fn hot(host: &str, guest: &str, read_only: bool) -> Mount {
    Mount {
        host: PathBuf::from(host),
        guest: PathBuf::from(guest),
        read_only,
    }
}

#[test]
fn test_extra_mounts_are_mounted_once_the_machine_runs_after_the_shims() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.shims = Some(PathBuf::from("/cache/shims/bin"));
    input.extra_mounts = vec![
        hot("/Users/me/notes", "/Users/me/notes", true),
        hot("/Users/me/out", "/data/out", false),
    ];
    let plan = plan_launch(&input).unwrap();
    let added: Vec<_> = hot_mounts(&plan)
        .into_iter()
        .map(|args| args.last().unwrap().clone())
        .collect();
    assert_eq!(
        added,
        [
            "/cache/shims/bin:/tmp/.workmux-shims/bin:ro",
            "/Users/me/notes:/Users/me/notes:ro",
            "/Users/me/out:/data/out",
        ]
    );
    assert_eq!(mounts(&plan).len(), 8, "hot mounts aren't boot mounts");
}

#[test]
fn test_hot_mounts_dont_count_against_the_boot_limit() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    // 11 boot mounts, the most smolvm boots with.
    input
        .git
        .writable
        .extend((0..3).map(|i| PathBuf::from(format!("/src/proj/.git/modules/m{i}/objects"))));
    input.shims = Some(PathBuf::from("/cache/shims/bin"));
    input.extra_mounts = (0..5)
        .map(|i| hot(&format!("/data/{i}"), &format!("/data/{i}"), true))
        .collect();
    let plan = plan_launch(&input).unwrap();
    assert_eq!(mounts(&plan).len(), 11);
    assert_eq!(hot_mounts(&plan).len(), 6);
}

#[test]
fn test_an_extra_mount_over_the_repository_boots_before_the_shares_inside_it() {
    // Mounted once the machine runs, it would hide the writable git shares.
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.extra_mounts = vec![
        hot("/Users/me/notes", "/Users/me/notes", true),
        hot("/src/proj", "/src/proj", true),
        hot("/src", "/src", true),
    ];
    let plan = plan_launch(&input).unwrap();
    let boot = mounts(&plan);
    assert_eq!(
        boot[..4],
        [
            "/src:/src:ro",
            "/src/proj:/src/proj:ro",
            "/src/proj__worktrees/feat:/src/proj__worktrees/feat",
            "/src/proj/.git:/src/proj/.git:ro",
        ]
    );
    assert_eq!(boot.len(), 10);
    let added: Vec<_> = hot_mounts(&plan)
        .into_iter()
        .map(|args| args.last().unwrap().clone())
        .collect();
    assert_eq!(added, ["/Users/me/notes:/Users/me/notes:ro"]);
}

#[test]
fn test_a_writable_extra_mount_over_git_metadata_is_an_error() {
    let sandbox = SandboxConfig::default();
    for guest in [
        "/src/proj/.git/hooks",
        "/src/proj",
        "/src/proj__worktrees/feat/.git",
    ] {
        let mut input = claude_input(&sandbox);
        input.extra_mounts = vec![hot("/Users/me/x", guest, false)];
        let error = plan_launch(&input).unwrap_err().to_string();
        assert!(
            error.contains("overlaps protected Git metadata"),
            "{guest}: {error}"
        );
        input.extra_mounts = vec![hot("/Users/me/x", guest, true)];
        assert!(plan_launch(&input).is_ok(), "{guest} read-only");
    }
}

fn identity() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "Ada Lovelace"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

#[test]
fn test_the_git_identity_reaches_the_agent_as_command_scope_config() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.git_identity = identity();
    let plan = plan_launch(&input).unwrap();
    assert_eq!(exec_env(&plan, "GIT_CONFIG_COUNT").as_deref(), Some("1"));
    assert_eq!(
        exec_env(&plan, "GIT_CONFIG_VALUE_0").as_deref(),
        Some("Ada Lovelace")
    );
    assert!(
        !mounts(&plan).iter().any(|m| m.contains("gitconfig")),
        "no ~/.gitconfig mount"
    );
}

#[test]
fn test_sandbox_env_values_reach_the_agent_by_name_only() {
    let sandbox = sandbox("env:\n  ZED: last\n  API_URL: \"https://x.test/a b\"\n");
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    assert_eq!(exec_passed(&plan), ["API_URL", "ZED"]);
    assert!(
        plan.exec
            .env
            .contains(&("API_URL".to_string(), "https://x.test/a b".to_string()))
    );
    assert!(
        plan.exec
            .env
            .contains(&("ZED".to_string(), "last".to_string()))
    );
    let argv = plan.exec.args.join(" ");
    assert!(!argv.contains("x.test") && !argv.contains("last"), "{argv}");
}

#[test]
fn test_orphaned_machines_are_deleted_before_the_panes_machine_is_created() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.orphans = vec!["wm-old-1".into(), "wm-old-2".into()];
    let plan = plan_launch(&input).unwrap();
    assert_eq!(
        prepare_kinds(&plan),
        [
            StepKind::DeleteOrphan,
            StepKind::DeleteOrphan,
            StepKind::CreateMachine,
            StepKind::StartMachine
        ]
    );
    assert_eq!(
        plan.prepare[1].invocation.args,
        strings(&["machine", "delete", "--name", "wm-old-2", "-f"])
    );
}

#[test]
fn test_a_shell_in_a_running_machine_runs_as_the_pane_user_with_its_home() {
    let exec = plan_shell_exec(&ShellExec {
        machine: "wm-p-1234abcd-claude-x1y2z3",
        user: GuestUser { uid: 501, gid: 20 },
        cwd: Path::new("/src/p__worktrees/feat"),
        command: "bash",
        terminal_env: vec![("TERM".into(), "xterm".into())],
        git_identity: identity(),
    });
    let args = &exec.args;
    assert_eq!(
        args[..4],
        strings(&["machine", "exec", "--name", "wm-p-1234abcd-claude-x1y2z3"])
    );
    assert!(args.contains(&"-it".to_string()), "{args:?}");
    assert!(has_pair(args, ["-u", "501:20"]), "{args:?}");
    assert!(has_pair(args, ["-w", "/src/p__worktrees/feat"]), "{args:?}");
    for var in [
        "HOME=/tmp",
        "PATH=/tmp/.local/bin:/usr/local/bin:/usr/bin:/bin",
        "GIT_CONFIG_COUNT=1",
        "GIT_CONFIG_KEY_0=user.name",
        "GIT_CONFIG_VALUE_0=Ada Lovelace",
        "TERM=xterm",
    ] {
        assert!(has_pair(args, ["-e", var]), "{var}: {args:?}");
    }
    assert_eq!(
        args[args.len() - 4..args.len() - 1],
        strings(&["--", "sh", "-c"])
    );
    assert!(args.last().unwrap().ends_with("; bash"), "{args:?}");
    assert!(exec.env.is_empty());
}

#[test]
fn test_a_shell_trusts_smolvms_bundle_only_where_the_machine_has_one() {
    // smolvm makes the bundle only for a machine with a credential binding,
    // which the pane's launch knew and the shell reads off the machine.
    let exec = plan_shell_exec(&ShellExec {
        machine: "wm-p-1234abcd-claude-x1y2z3",
        user: GuestUser { uid: 501, gid: 20 },
        cwd: Path::new("/src/p__worktrees/feat"),
        command: "echo \"$NIX_SSL_CERT_FILE\"",
        terminal_env: Vec::new(),
        git_identity: Vec::new(),
    });
    let script = exec.args.last().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let run = |bundle: &Path| {
        let script = script.replace("/run/smolvm/ca-bundle.pem", &bundle.to_string_lossy());
        let out = std::process::Command::new("sh")
            .args(["-c", &script])
            .env_remove("NIX_SSL_CERT_FILE")
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let bundle = dir.path().join("ca-bundle.pem");
    assert_eq!(run(&bundle), "", "no bundle, no binding");
    std::fs::write(&bundle, "").unwrap();
    assert_eq!(run(&bundle), bundle.to_string_lossy());
}

#[test]
fn test_without_rpc_the_guest_gets_no_rpc_variables() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.rpc = None;
    let plan = plan_launch(&input).unwrap();
    assert!(
        !plan.exec.args.iter().any(|a| a.starts_with("WM_")),
        "{:?}",
        plan.exec.args
    );
    assert!(plan.exec.env.is_empty());
}

#[test]
fn test_the_rpc_token_reaches_smolvm_by_name_only() {
    let sandbox = SandboxConfig::default();
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    let invocations = plan
        .prepare
        .iter()
        .map(|step| &step.invocation)
        .chain([&plan.exec, &plan.delete]);
    for invocation in invocations {
        assert!(
            invocation.args.iter().all(|a| !a.contains("s3cret-token")),
            "{:?}",
            invocation.args
        );
    }
    assert!(has_pair(&plan.exec.args, ["-e", "WM_RPC_TOKEN"]));
    assert_eq!(
        plan.exec.env,
        [("WM_RPC_TOKEN".to_string(), "s3cret-token".to_string())]
    );
}

#[test]
fn test_resources_become_create_flags_only_when_set() {
    let cases: [(&str, Option<&[&str]>); 3] = [
        ("{}", None),
        ("cpus: 6\n", Some(&["--cpus", "6"])),
        (
            "cpus: 2\nmemory: 1.5GiB\n",
            Some(&["--cpus", "2", "--mem", "1536"]),
        ),
    ];
    for (yaml, expected) in cases {
        let sandbox = SandboxConfig {
            smolvm: serde_yaml::from_str(yaml).unwrap(),
            ..Default::default()
        };
        let args = plan_launch(&claude_input(&sandbox)).unwrap().prepare[0]
            .invocation
            .args
            .clone();
        let has_resources = args.iter().any(|a| a == "--cpus" || a == "--mem");
        match expected {
            None => assert!(!has_resources, "{yaml}: {args:?}"),
            Some(flags) => {
                let flags = strings(flags);
                assert!(
                    args.windows(flags.len()).any(|w| w == flags.as_slice()),
                    "{yaml}: {args:?}"
                );
            }
        }
    }
}

#[test]
fn test_the_pane_runs_in_its_own_directory_inside_the_worktree() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.pane_cwd = Path::new("/src/proj__worktrees/feat/backend");
    let plan = plan_launch(&input).unwrap();
    let workdir = plan.exec.args.windows(2).find(|w| w[0] == "-w").unwrap();
    assert_eq!(workdir[1], "/src/proj__worktrees/feat/backend");

    input.pane_cwd = Path::new("/elsewhere");
    let error = plan_launch(&input).unwrap_err().to_string();
    assert!(error.contains("/elsewhere"), "{error}");
}

#[test]
fn test_a_codex_pane_mounts_codex_home_without_claudes_config() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.agent = "codex";
    input.command = "codex";
    input.agent_config_dir = Some(PathBuf::from("/Users/me/.codex"));
    let plan = plan_launch(&input).unwrap();
    let create = &plan.prepare[0].invocation.args;
    assert!(
        plan.pack.build.steps[0]
            .invocation
            .args
            .contains(&"ghcr.io/raine/workmux-sandbox:codex".to_string())
    );
    assert_ne!(
        plan.pack.build.name,
        pack_name(&sandbox),
        "codex has a pack of its own"
    );
    assert!(create.contains(&"/Users/me/.codex:/home/user/.codex".to_string()));
    assert!(
        !create.iter().any(|a| a.contains("claude-sandbox-config")),
        "{create:?}"
    );
    assert!(
        plan.exec
            .args
            .contains(&"CODEX_HOME=/home/user/.codex".to_string())
    );
    assert_eq!(plan.exec.args.last().unwrap(), "codex");
}

/// A sandbox config from YAML.
fn sandbox(yaml: &str) -> SandboxConfig {
    serde_yaml::from_str(yaml).unwrap()
}

/// A plan for `sandbox` whose supervisor environment sets `set`.
fn plan_with_env(sandbox: &SandboxConfig, set: &[&str]) -> Result<LaunchPlan> {
    let mut input = claude_input(sandbox);
    input.host_env = set.iter().map(|name| name.to_string()).collect();
    plan_launch(&input)
}

/// The secret refs and credential bindings of a plan's create, as
/// `flag value` strings.
fn credential_flags(plan: &LaunchPlan) -> Vec<String> {
    let create = &plan.prepare[0].invocation.args;
    create
        .windows(2)
        .filter(|pair| {
            ["--secret-env", "--secret-keychain", "--credential"].contains(&pair[0].as_str())
        })
        .map(|pair| format!("{} {}", pair[0], pair[1]))
        .collect()
}

/// The variables the exec passes by name from smolvm's environment,
/// besides the RPC token.
fn exec_passed(plan: &LaunchPlan) -> Vec<String> {
    plan.exec
        .args
        .windows(2)
        .filter(|pair| pair[0] == "-e" && !pair[1].contains('=') && pair[1] != "WM_RPC_TOKEN")
        .map(|pair| pair[1].clone())
        .collect()
}

const GITHUB_HOSTS: &str = "api.github.com,uploads.github.com";

#[test]
fn test_github_tokens_become_placeholders_and_other_variables_pass_by_name() {
    let sandbox = sandbox("env_passthrough: [GITHUB_TOKEN, GH_TOKEN, EDITOR]\n");
    let plan = plan_with_env(&sandbox, &["GITHUB_TOKEN", "GH_TOKEN", "EDITOR"]).unwrap();
    assert_eq!(
        credential_flags(&plan),
        [
            "--secret-env GITHUB_TOKEN=GITHUB_TOKEN".to_string(),
            format!("--credential GITHUB_TOKEN=GITHUB_TOKEN@{GITHUB_HOSTS}"),
            "--secret-env GH_TOKEN=GH_TOKEN".to_string(),
            format!("--credential GH_TOKEN=GH_TOKEN@{GITHUB_HOSTS}"),
        ]
    );
    assert_eq!(exec_passed(&plan), ["EDITOR"]);
    // The supervisor's environment holds the values; the plan only names them.
    assert!(
        plan.prepare
            .iter()
            .all(|step| step.invocation.env.is_empty())
    );
}

#[test]
fn test_a_passthrough_variable_the_host_doesnt_set_isnt_passed() {
    let sandbox = sandbox("env_passthrough: [GITHUB_TOKEN, EDITOR]\n");
    let plan = plan_with_env(&sandbox, &[]).unwrap();
    assert!(credential_flags(&plan).is_empty());
    assert!(exec_passed(&plan).is_empty());
}

#[test]
fn test_listed_credentials_choose_hosts_mode_and_source() {
    let sandbox = sandbox(
        "env_passthrough: [NPM_TOKEN, GH_TOKEN, KEYED]\n\
             smolvm:\n  credentials:\n    \
             NPM_TOKEN: { hosts: [registry.npmjs.org] }\n    \
             GH_TOKEN: { hosts: [ghe.example.com], from_keychain: gh/me }\n    \
             KEYED: { hosts: [api.example.com, api2.example.com], mode: { set_header: X-Api-Key }, from_keychain: keyed }\n    \
             SOURCED: { hosts: [sourced.example.com], from_keychain: sourced/me }\n",
    );
    let plan = plan_with_env(&sandbox, &["NPM_TOKEN", "GH_TOKEN", "KEYED", "SOURCED"]).unwrap();
    assert_eq!(
        credential_flags(&plan),
        [
            "--secret-env NPM_TOKEN=NPM_TOKEN",
            "--credential NPM_TOKEN=NPM_TOKEN@registry.npmjs.org",
            "--secret-keychain GH_TOKEN=gh/me",
            "--credential GH_TOKEN=GH_TOKEN@ghe.example.com",
            "--secret-keychain KEYED=keyed",
            "--credential KEYED=KEYED@api.example.com,api2.example.com:set-header=X-Api-Key",
            // Not passed through, but it has its own source.
            "--secret-keychain SOURCED=sourced/me",
            "--credential SOURCED=SOURCED@sourced.example.com",
        ]
    );
    assert!(exec_passed(&plan).is_empty());
}

/// smolvm feeds a binding only from a ref named after its ENV_VAR. A ref
/// named after anything else injects the real value into the guest
/// (measured on smolvm 1.36.1), so every ref must carry the variable's name.
#[test]
fn test_every_secret_ref_is_named_after_the_variable_its_credential_binds() {
    let sandbox = sandbox(
        "env_passthrough: [GITHUB_TOKEN, A, B]\n\
             smolvm:\n  credentials:\n    \
             A: { hosts: [a.example.com], from_keychain: svc/acct }\n    \
             B: { hosts: [b.example.com] }\n    \
             C: { hosts: [c.example.com], from_keychain: svc/c }\n",
    );
    let plan = plan_with_env(&sandbox, &["GITHUB_TOKEN", "A", "B"]).unwrap();
    let flags = credential_flags(&plan);
    let bindings: Vec<&String> = flags
        .iter()
        .filter(|f| f.starts_with("--credential "))
        .collect();
    assert_eq!(bindings.len(), 4);
    for binding in bindings {
        let spec = binding.strip_prefix("--credential ").unwrap();
        let (name, rest) = spec.split_once('=').unwrap();
        let (env_var, _) = rest.split_once('@').unwrap();
        assert_eq!(name, env_var, "{binding}");
        let refs: Vec<&String> = flags
            .iter()
            .filter(|f| f.starts_with("--secret-") && f.contains(&format!(" {env_var}=")))
            .collect();
        assert_eq!(refs.len(), 1, "{binding}: {flags:?}");
    }
    assert!(
        flags
            .iter()
            .filter(|f| f.starts_with("--secret-"))
            .all(|f| f.contains(" GITHUB_TOKEN=")
                || f.contains(" A=")
                || f.contains(" B=")
                || f.contains(" C=")),
        "{flags:?}"
    );
}

#[test]
fn test_under_deny_built_in_hosts_narrow_to_the_allowlist() {
    let cases: [(&str, &[&str]); 3] = [
        (
            "[api.github.com]",
            &["--credential GITHUB_TOKEN=GITHUB_TOKEN@api.github.com"],
        ),
        (
            "[\"*.github.com\"]",
            &["--credential GITHUB_TOKEN=GITHUB_TOKEN@api.github.com,uploads.github.com"],
        ),
        ("[example.com]", &[]),
    ];
    for (domains, expected) in cases {
        let mut sandbox = deny(domains);
        sandbox.env_passthrough = Some(vec!["GITHUB_TOKEN".into()]);
        let plan = plan_with_env(&sandbox, &["GITHUB_TOKEN"]).unwrap();
        let bindings: Vec<String> = credential_flags(&plan)
            .into_iter()
            .filter(|f| f.starts_with("--credential"))
            .collect();
        assert_eq!(bindings, expected, "{domains}");
        if expected.is_empty() {
            assert!(credential_flags(&plan).is_empty(), "{domains}");
            assert!(exec_passed(&plan).is_empty(), "{domains}");
            assert!(
                plan.notes
                    .iter()
                    .any(|n| n.contains("GITHUB_TOKEN") && n.contains("allowed_domains")),
                "{:?}",
                plan.notes
            );
        }
    }
}

#[test]
fn test_agent_tokens_become_placeholders_with_no_config() {
    let sandbox = sandbox(
        "env_passthrough: [ANTHROPIC_API_KEY, CLAUDE_CODE_OAUTH_TOKEN, OPENAI_API_KEY, GEMINI_API_KEY]\n",
    );
    let plan = plan_with_env(
        &sandbox,
        &[
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
        ],
    )
    .unwrap();
    let bindings: Vec<String> = credential_flags(&plan)
        .into_iter()
        .filter(|f| f.starts_with("--credential"))
        .collect();
    assert_eq!(
        bindings,
        [
            "--credential ANTHROPIC_API_KEY=ANTHROPIC_API_KEY@api.anthropic.com",
            "--credential CLAUDE_CODE_OAUTH_TOKEN=CLAUDE_CODE_OAUTH_TOKEN@api.anthropic.com",
            "--credential OPENAI_API_KEY=OPENAI_API_KEY@api.openai.com",
            "--credential GEMINI_API_KEY=GEMINI_API_KEY@generativelanguage.googleapis.com",
        ]
    );
    assert!(exec_passed(&plan).is_empty());
}

/// A plan whose GitHub token values git's header is derived from are
/// `tokens`.
fn plan_with_tokens(sandbox: &SandboxConfig, tokens: &[(&str, &str)]) -> LaunchPlan {
    let mut input = claude_input(sandbox);
    input.host_env = tokens.iter().map(|(name, _)| name.to_string()).collect();
    input.github_tokens = tokens
        .iter()
        .map(|(name, value)| (name.to_string(), SecretValue::new(value.to_string())))
        .collect();
    plan_launch(&input).unwrap()
}

fn start_env(plan: &LaunchPlan) -> &[(String, String)] {
    &plan
        .prepare
        .iter()
        .find(|step| step.kind == StepKind::StartMachine)
        .unwrap()
        .invocation
        .env
}

const GIT_BINDING: &str =
    "--credential WM_GITHUB_GIT_AUTH=WM_GITHUB_GIT_AUTH@github.com:set-header=Authorization";

#[test]
fn test_a_github_token_also_becomes_gits_basic_header_for_github_com() {
    let sandbox = sandbox("env_passthrough: [GITHUB_TOKEN, GH_TOKEN]\n");
    let plan = plan_with_tokens(
        &sandbox,
        &[("GITHUB_TOKEN", "ghp-other"), ("GH_TOKEN", "ghp-throwaway")],
    );
    let flags = credential_flags(&plan);
    assert_eq!(
        flags[flags.len() - 2..],
        [
            "--secret-env WM_GITHUB_GIT_AUTH=WM_GITHUB_GIT_AUTH".to_string(),
            GIT_BINDING.to_string()
        ]
    );
    // GH_TOKEN first, as gh reads them; base64 without wrapping.
    assert_eq!(
        start_env(&plan),
        [(
            "WM_GITHUB_GIT_AUTH".to_string(),
            "Basic eC1hY2Nlc3MtdG9rZW46Z2hwLXRocm93YXdheQ==".to_string()
        )]
    );
    // Only in start's environment: not create's, the exec's, or argv.
    let everything = format!("{plan:?}");
    assert!(!everything.contains("eC1hY2Nlc3MtdG9rZW46"), "{everything}");
    assert!(!everything.contains("ghp-throwaway"), "{everything}");
    assert!(plan.prepare[0].invocation.env.is_empty());
    assert!(
        plan.exec
            .env
            .iter()
            .all(|(key, _)| key != "WM_GITHUB_GIT_AUTH")
    );
}

#[test]
fn test_a_long_token_is_encoded_on_one_line() {
    let sandbox = sandbox("env_passthrough: [GITHUB_TOKEN]\n");
    let token = "github_pat_".to_string() + &"x".repeat(82);
    let plan = plan_with_tokens(&sandbox, &[("GITHUB_TOKEN", &token)]);
    let (_, value) = &start_env(&plan)[0];
    assert!(value.len() > 76, "{value}");
    assert!(!value.contains(['\n', '\r']), "{value}");
}

#[test]
fn test_gits_header_follows_the_github_tokens_placement() {
    let deny_without = {
        let mut sandbox = deny("[api.github.com]");
        sandbox.env_passthrough = Some(vec!["GH_TOKEN".into()]);
        sandbox
    };
    let deny_with = {
        let mut sandbox = deny("[api.github.com, github.com]");
        sandbox.env_passthrough = Some(vec!["GH_TOKEN".into()]);
        sandbox
    };
    let only_git = {
        let mut sandbox = deny("[github.com]");
        sandbox.env_passthrough = Some(vec!["GH_TOKEN".into()]);
        sandbox
    };
    let listed = sandbox(
        "env_passthrough: [GH_TOKEN]\n\
             smolvm:\n  credentials:\n    GH_TOKEN: { hosts: [ghe.example.com] }\n",
    );
    let cases: [(&str, &SandboxConfig, bool, &str); 4] = [
        (
            "deny without github.com",
            &deny_without,
            false,
            "github.com isn't in",
        ),
        ("deny with github.com", &deny_with, true, ""),
        ("deny with only github.com", &only_git, true, ""),
        ("hosts listed", &listed, false, ""),
    ];
    for (case, sandbox, bound, note) in cases {
        let plan = plan_with_tokens(sandbox, &[("GH_TOKEN", "ghp-throwaway")]);
        let flags = credential_flags(&plan);
        assert_eq!(
            flags.iter().any(|f| f == GIT_BINDING),
            bound,
            "{case}: {flags:?}"
        );
        assert_eq!(start_env(&plan).is_empty(), !bound, "{case}");
        if !note.is_empty() {
            assert!(
                plan.notes.iter().any(|n| n.contains(note)),
                "{case}: {:?}",
                plan.notes
            );
        }
    }
}

#[test]
fn test_gits_header_is_never_derived_from_a_keychain_source() {
    let sandbox = sandbox("smolvm:\n  credentials:\n    GH_TOKEN: { from_keychain: gh-work }\n");
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    assert!(!credential_flags(&plan).iter().any(|f| f == GIT_BINDING));
    assert!(
        plan.notes
            .iter()
            .any(|n| n.contains("git over HTTPS") && n.contains("GH_TOKEN")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn test_a_listed_credential_nothing_passes_in_is_noted_not_passed() {
    let sandbox = sandbox(
        "smolvm:\n  credentials:\n    NPM_TOKEN: { hosts: [registry.npmjs.org] }\n    \
         KEYED: { hosts: [api.example.com], from_keychain: keyed }\n",
    );
    let plan = plan_with_env(&sandbox, &["NPM_TOKEN"]).unwrap();
    assert!(
        !credential_flags(&plan)
            .iter()
            .any(|f| f.contains("NPM_TOKEN"))
    );
    assert!(exec_passed(&plan).is_empty());
    assert!(
        plan.notes
            .iter()
            .any(|n| n.contains("NPM_TOKEN") && n.contains("env_passthrough")),
        "{:?}",
        plan.notes
    );
    assert!(
        !plan.notes.iter().any(|n| n.contains("KEYED")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn test_nix_trusts_smolvms_bundle_only_when_the_machine_has_a_credential_binding() {
    let sandbox = sandbox("env_passthrough: [GH_TOKEN, EDITOR]\n");
    let bound = plan_with_env(&sandbox, &["GH_TOKEN"]).unwrap();
    assert_eq!(
        exec_env(&bound, "NIX_SSL_CERT_FILE").as_deref(),
        Some("/run/smolvm/ca-bundle.pem")
    );
    let unbound = plan_with_env(&sandbox, &["EDITOR"]).unwrap();
    assert_eq!(exec_env(&unbound, "NIX_SSL_CERT_FILE"), None);

    // Git's github.com header alone: GH_TOKEN's own hosts are closed.
    let mut only_git = deny("[github.com]");
    only_git.env_passthrough = Some(vec!["GH_TOKEN".into()]);
    let git = plan_with_tokens(&only_git, &[("GH_TOKEN", "ghp-throwaway")]);
    assert_eq!(credential_flags(&git).last().unwrap(), GIT_BINDING);
    assert!(
        !credential_flags(&git)
            .iter()
            .any(|flag| flag.starts_with("--credential GH_TOKEN"))
    );
    assert_eq!(
        exec_env(&git, "NIX_SSL_CERT_FILE").as_deref(),
        Some("/run/smolvm/ca-bundle.pem")
    );

    // Whatever the pane's toolchain.
    for toolchain in [DetectedToolchain::Flake, DetectedToolchain::Devbox] {
        let mut input = claude_input(&sandbox);
        input.host_env = vec!["GH_TOKEN".into()];
        input.toolchain = toolchain.clone();
        let plan = plan_launch(&input).unwrap();
        assert_eq!(
            exec_env(&plan, "NIX_SSL_CERT_FILE").as_deref(),
            Some("/run/smolvm/ca-bundle.pem"),
            "{toolchain:?}"
        );
    }
}

fn deny(domains: &str) -> SandboxConfig {
    SandboxConfig {
        network: serde_yaml::from_str(&format!("policy: deny\nallowed_domains: {domains}\n"))
            .unwrap(),
        ..Default::default()
    }
}

/// The network flags of a plan's create: everything after the pack
/// sidecar up to the first mount or resource flag.
fn network_flags(plan: &LaunchPlan) -> Vec<String> {
    let create = &plan.prepare[0].invocation.args;
    let from = create.iter().position(|a| a == "--from").unwrap() + 2;
    create[from..]
        .iter()
        .take_while(|a| !["-v", "--cpus", "--mem"].contains(&a.as_str()))
        .cloned()
        .collect()
}

#[test]
fn test_network_policies_become_create_flags() {
    let gateway = [
        "--block-private",
        "--allow-private",
        "100.96.0.1/32",
        "--allow-private",
        "127.0.0.1/32",
    ];
    let virtio = ["--net", "--net-backend", "virtio-net"];
    let cases: Vec<(&str, SandboxConfig, Vec<&str>)> = vec![
        ("allow", SandboxConfig::default(), virtio.to_vec()),
        (
            "deny with hosts",
            deny("[api.anthropic.com, '*.githubusercontent.com']"),
            [
                &virtio[..],
                &gateway[..],
                &[
                    "--allow-host-pattern",
                    "api.anthropic.com",
                    "--allow-host-pattern",
                    "*.githubusercontent.com",
                ][..],
            ]
            .concat(),
        ),
        (
            "deny with no hosts allows only the gateway",
            deny("[]"),
            [
                &virtio[..],
                &gateway[..],
                &["--allow-cidr", "100.96.0.1/32"][..],
            ]
            .concat(),
        ),
        (
            "deny with no list at all",
            SandboxConfig {
                network: serde_yaml::from_str("policy: deny\n").unwrap(),
                ..Default::default()
            },
            [
                &virtio[..],
                &gateway[..],
                &["--allow-cidr", "100.96.0.1/32"][..],
            ]
            .concat(),
        ),
    ];
    for (name, sandbox, expected) in cases {
        let plan = plan_launch(&claude_input(&sandbox)).unwrap();
        assert_eq!(network_flags(&plan), strings(&expected), "{name}");
    }
}

#[test]
fn test_private_addresses_of_an_exact_host_that_allows_them_are_reopened() {
    let sandbox = deny("[{host: registry.corp.example, allow_private_ips: true}, public.example]");
    let mut input = claude_input(&sandbox);
    input.private_hosts = vec![
        (
            "registry.corp.example".into(),
            ["10.1.2.3", "93.184.216.34", "127.0.0.1", "fd00::7"]
                .iter()
                .map(|ip| ip.parse().unwrap())
                .collect(),
        ),
        // Listed without allow_private_ips: its private address stays closed.
        ("public.example".into(), vec!["10.9.9.9".parse().unwrap()]),
    ];
    let flags = network_flags(&plan_launch(&input).unwrap());
    let reopened: Vec<_> = flags
        .windows(2)
        .filter(|w| w[0] == "--allow-private")
        .map(|w| w[1].as_str())
        .collect();
    // Public addresses need no reopening, and loopback stays closed, as
    // on the container backend's proxy (the gateway's own CIDRs aside).
    assert_eq!(
        reopened,
        [
            "100.96.0.1/32",
            "127.0.0.1/32",
            "10.1.2.3/32",
            "fd00::7/128"
        ]
    );
    assert!(
        flags
            .windows(2)
            .any(|w| w == ["--allow-host-pattern", "registry.corp.example"])
    );
    assert!(
        flags
            .windows(2)
            .any(|w| w == ["--allow-host-pattern", "public.example"])
    );
}

#[test]
fn test_deny_refuses_ip_literals_even_past_config_validation() {
    let sandbox = deny("['10.0.0.1']");
    let error = plan_launch(&claude_input(&sandbox))
        .unwrap_err()
        .to_string();
    assert!(error.contains("10.0.0.1"), "{error}");
}

#[test]
fn test_deny_notes_where_smolvm_differs_from_the_container_proxy() {
    let plan = plan_launch(&claude_input(&SandboxConfig::default())).unwrap();
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);

    let plan = plan_launch(&claude_input(&deny("[example.com]"))).unwrap();
    assert!(
        plan.notes.iter().any(|n| n.contains("every port")),
        "{:?}",
        plan.notes
    );
    assert!(!plan.notes.iter().any(|n| n.contains("max_connections")));

    let mut sandbox = deny("[example.com]");
    sandbox.network.max_connections = Some(16);
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    assert!(
        plan.notes.iter().any(|n| n.contains("max_connections")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn test_on_linux_hosts_machines_start_with_vmm_confinement() {
    // The pane's machine and the pack build's base machine alike.
    let sandbox = SandboxConfig::default();
    let start_envs = |confine_vmm: bool| {
        let plan = plan_launch(&LaunchInput {
            confine_vmm,
            ..claude_input(&sandbox)
        })
        .unwrap();
        let base = plan
            .pack
            .build
            .steps
            .iter()
            .find(|step| step.label == "start the base machine")
            .unwrap()
            .invocation
            .env
            .clone();
        [start_env(&plan).to_vec(), base]
    };
    for env in start_envs(false) {
        assert!(env.is_empty(), "{env:?}");
    }
    for env in start_envs(true) {
        assert_eq!(
            env,
            [
                ("SMOLVM_SECCOMP".to_string(), "enforce".to_string()),
                ("SMOLVM_LANDLOCK".to_string(), "enforce".to_string()),
            ]
        );
    }
}

fn mounts(plan: &LaunchPlan) -> Vec<&str> {
    let create = plan
        .prepare
        .iter()
        .find(|step| step.kind == StepKind::CreateMachine)
        .unwrap();
    create
        .invocation
        .args
        .windows(2)
        .filter(|w| w[0] == "-v")
        .map(|w| w[1].as_str())
        .collect()
}

#[test]
fn test_more_mounts_than_smolvm_boots_with_is_an_error_naming_the_limit() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    // The worktree, .git, four shares and two agent dirs make 8.
    input
        .git
        .writable
        .extend((0..4).map(|i| PathBuf::from(format!("/src/proj/.git/modules/m{i}/objects"))));
    let error = plan_launch(&input).unwrap_err().to_string();
    assert!(error.contains("at most 11 mounts"), "{error}");
    assert!(error.contains("needs 12 mounts"), "{error}");

    input.git.writable.pop();
    assert_eq!(mounts(&plan_launch(&input).unwrap()).len(), 11);
}

#[test]
fn test_a_path_with_a_colon_is_refused_at_boot_or_once_running() {
    let sandbox = SandboxConfig::default();
    let worktree = PathBuf::from("/src/proj__worktrees/a:b");
    let mut boot = claude_input(&sandbox);
    boot.worktree = &worktree;
    boot.pane_cwd = &worktree;
    let mut hot_mount = claude_input(&sandbox);
    hot_mount.extra_mounts = vec![hot("/Users/me/a:b", "/data/ab", true)];
    for (input, path) in [
        (boot, "/src/proj__worktrees/a:b"),
        (hot_mount, "/Users/me/a:b"),
    ] {
        let error = plan_launch(&input).unwrap_err().to_string();
        assert!(error.contains(path), "{error}");
        assert!(error.contains("':'"), "{error}");
    }
}

fn step_labels(plan: &LaunchPlan) -> Vec<&str> {
    plan.pack
        .build
        .steps
        .iter()
        .map(|step| step.label.as_str())
        .collect()
}

#[test]
fn test_excluded_files_is_refused_at_launch_and_other_container_settings_are_ignored() {
    let masked = sandbox("container:\n  excluded_files: [.env]\n");
    let error = plan_launch(&claude_input(&masked)).unwrap_err().to_string();
    assert!(
        error.contains("sandbox.container.excluded_files"),
        "{error}"
    );
    assert!(error.contains("smolvm"), "{error}");

    // As on Lima, settings for a container runtime don't apply.
    let runtime = sandbox(
        "container:\n  devices: [/dev/fuse]\n  group_add: [video]\n  cap_add: [NET_ADMIN]\n  \
         security_opt: [seccomp=unconfined]\n  oci_runtime: runsc\n",
    );
    plan_launch(&claude_input(&runtime)).unwrap();
}

#[test]
fn test_a_missing_pack_is_built_from_a_plain_base_before_the_machine_is_created() {
    let sandbox = SandboxConfig::default();
    let plan = plan_launch(&claude_input(&sandbox)).unwrap();
    let pack = &plan.pack.build;

    assert_eq!(plan.pack.when, PackWhen::BuildFirst);
    assert!(
        pack.name.starts_with("wm-pack-proj-0a1b2c3d-"),
        "{}",
        pack.name
    );
    assert_eq!(pack.name.len(), "wm-pack-proj-0a1b2c3d-".len() + 8);
    assert_eq!(
        pack.sidecar,
        PathBuf::from(format!(
            "/state/smolvm-packs/0a1b2c3d4e5f6a7b/{}.smolmachine",
            pack.name
        ))
    );
    assert_eq!(
        step_labels(&plan),
        [
            "create the base machine",
            "start the base machine",
            "add the guest user",
            "stop the base machine",
            "pack the base machine",
        ]
    );
    // Plain --net, and nothing a pack would carry into every machine:
    // no env, workdir, user, credentials or secret refs.
    let create = &pack.steps[0].invocation.args;
    assert_eq!(
        create[..4],
        strings(&["machine", "create", "--name", &pack.name])
    );
    assert!(has_pair(create, ["--label", "workmux=1"]), "{create:?}");
    assert!(has_pair(create, ["--label", "wm-agent=pack"]), "{create:?}");
    assert!(
        has_pair(create, ["--image", "ghcr.io/raine/workmux-sandbox:claude"]),
        "{create:?}"
    );
    assert!(create.contains(&"--net".to_string()), "{create:?}");
    for flag in [
        "-e",
        "-w",
        "-u",
        "-v",
        "--net-backend",
        "--secret-env",
        "--secret-keychain",
        "--credential",
    ] {
        assert!(!create.contains(&flag.to_string()), "{flag}: {create:?}");
    }
    assert!(pack.steps[0].invocation.env.is_empty());

    // Every pack, with a toolchain or not, gives the guest user a passwd
    // entry: Nix as the user needs it to realise the toolchain.
    let add_user = &pack.steps[2].invocation.args;
    assert_eq!(
        add_user[..6],
        strings(&["machine", "exec", "--name", &pack.name, "-u", "0:0"])
    );
    let script = add_user.last().unwrap();
    assert!(script.contains("getent passwd 501"), "{script}");
    assert!(
        script.contains("workmux-501:x:501:20:workmux:/tmp:/bin/sh"),
        "{script}"
    );
    assert!(script.contains("/etc/passwd"), "{script}");

    let packing = &pack.steps[4].invocation.args;
    assert_eq!(
        packing[..4],
        strings(&["pack", "create", "--from-vm", &pack.name])
    );
    let building = format!(
        "/state/smolvm-packs/0a1b2c3d4e5f6a7b/.{}.building",
        pack.name
    );
    assert!(has_pair(packing, ["-o", &building]), "{packing:?}");
    assert_eq!(
        pack.delete_base.args,
        strings(&["machine", "delete", "--name", &pack.name, "-f"])
    );
}

#[test]
fn test_a_locally_built_image_is_packed_from_its_saved_archive() {
    let sandbox = SandboxConfig::default();
    let registry = plan_launch(&claude_input(&sandbox)).unwrap().pack.build;
    let mut input = claude_input(&sandbox);
    let archive = PathBuf::from("/state/smolvm-images/claude.tar");
    input.pack.local_images.insert(
        crate::sandbox::smolvm::pack::image_slot("ghcr.io/raine/workmux-sandbox:claude"),
        archive.clone(),
    );
    let local = plan_launch(&input).unwrap().pack.build;

    let image_arg = |build: &PackBuild| {
        let args = &build.steps[0].invocation.args;
        let at = args.iter().position(|arg| arg == "--image").unwrap();
        args[at + 1].clone()
    };
    assert_eq!(image_arg(&local), "/state/smolvm-images/claude.tar");
    assert_eq!(image_arg(&registry), "ghcr.io/raine/workmux-sandbox:claude");
    assert_eq!(
        local.current_marker, registry.current_marker,
        "the archive stands in for the image, in the image's slot"
    );

    // Another agent's image isn't the archive's.
    let mut codex = claude_input(&sandbox);
    codex.agent = "codex";
    codex.pack = input.pack.clone();
    let codex = plan_launch(&codex).unwrap().pack.build;
    assert_eq!(image_arg(&codex), "ghcr.io/raine/workmux-sandbox:codex");
}

#[test]
fn test_a_present_pack_is_used_as_is() {
    let sandbox = SandboxConfig::default();
    let name = pack_name(&sandbox);
    let mut input = claude_input(&sandbox);
    input.pack = pack_input(&["wm-pack-proj-0a1b2c3d-00000000", &name]);
    let plan = plan_launch(&input).unwrap();
    assert_eq!(plan.pack.when, PackWhen::Present);
    assert_eq!(plan.pack.build.name, name);
    assert!(
        plan.prepare[0]
            .invocation
            .args
            .contains(&plan.pack.build.sidecar.to_string_lossy().into_owned())
    );
}

#[test]
fn test_a_changed_input_names_a_new_pack_which_is_built() {
    let base = SandboxConfig::default();
    let current = pack_name(&base);
    let changes: [(&str, SandboxConfig); 3] = [
        (
            "provision",
            SandboxConfig {
                smolvm: serde_yaml::from_str("provision: apt-get install -y tree\n").unwrap(),
                ..Default::default()
            },
        ),
        (
            "image",
            SandboxConfig {
                image: Some("alpine".into()),
                ..Default::default()
            },
        ),
        (
            "toolchain mode",
            SandboxConfig {
                toolchain: Some(ToolchainMode::Off),
                ..Default::default()
            },
        ),
    ];
    for (what, sandbox) in changes {
        let mut input = claude_input(&sandbox);
        input.pack = pack_input(&[&current]);
        let plan = plan_launch(&input).unwrap();
        assert_ne!(plan.pack.build.name, current, "{what}");
        assert_eq!(plan.pack.when, PackWhen::BuildFirst, "{what}");
    }

    // The default branch's toolchain files, workmux's version and smolvm's
    // (a newer smolvm may not read an older one's pack) too.
    let mut input = claude_input(&base);
    input.pack = pack_input(&[&current]);
    input.pack.toolchain = PackToolchain {
        kind: DetectedToolchain::Flake,
        files: vec![("flake.nix".into(), b"{ }".to_vec())],
        source: None,
    };
    assert_ne!(plan_launch(&input).unwrap().pack.build.name, current);
    let mut input = claude_input(&base);
    input.pack = pack_input(&[&current]);
    input.pack.workmux_version = "10.0.0".into();
    assert_ne!(plan_launch(&input).unwrap().pack.build.name, current);
    let mut input = claude_input(&base);
    input.pack = pack_input(&[&current]);
    input.pack.smolvm_version = "smolvm 1.37.0".into();
    let plan = plan_launch(&input).unwrap();
    assert_ne!(plan.pack.build.name, current);
    assert_eq!(plan.pack.when, PackWhen::BuildFirst);
}

/// A flake toolchain of `files` at commit `c0ffee` of `/src/proj`.
fn toolchain_at_commit(files: &[(&str, &str)]) -> PackToolchain {
    PackToolchain {
        kind: DetectedToolchain::Flake,
        files: files
            .iter()
            .map(|(name, body)| (name.to_string(), body.as_bytes().to_vec()))
            .collect(),
        source: Some(ContextSource {
            repo: PathBuf::from("/src/proj"),
            commit: "c0ffee".into(),
        }),
    }
}

#[test]
fn test_the_base_machine_mounts_the_pack_context_read_only_and_no_step_carries_files() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.pack.toolchain = toolchain_at_commit(&[
        ("flake.nix", "{ outputs = _: { flake-marker = 1; }; }"),
        ("flake.lock", "lock-marker"),
    ]);
    let plan = plan_launch(&input).unwrap();
    let pack = &plan.pack.build;

    let staging = PathBuf::from(format!(
        "/state/smolvm-packs/0a1b2c3d4e5f6a7b/.{}.context",
        pack.name
    ));
    let context = pack
        .context
        .as_ref()
        .expect("a toolchain pack has a context");
    assert_eq!(context.staging, staging);
    assert_eq!(context.source.repo, PathBuf::from("/src/proj"));
    assert_eq!(context.source.commit, "c0ffee");
    let create = &pack.steps[0].invocation.args;
    assert!(
        create.windows(2).any(|w| w
            == [
                "-v".to_string(),
                format!("{}:/var/lib/workmux/pack-context:ro", staging.display())
            ]),
        "{create:?}"
    );
    for step in &pack.steps {
        let args = step.invocation.args.join(" ");
        for marker in ["flake-marker", "lock-marker", "base64"] {
            assert!(!args.contains(marker), "{}: {args}", step.label);
        }
    }

    // A pack without a toolchain has no context and mounts nothing.
    let plain = plan_launch(&claude_input(&sandbox)).unwrap().pack.build;
    assert!(plain.context.is_none());
    assert!(!plain.steps[0].invocation.args.contains(&"-v".to_string()));
}

#[test]
fn test_provision_runs_as_root_and_the_default_branchs_shell_is_realised_as_the_user() {
    let sandbox = SandboxConfig {
        smolvm: serde_yaml::from_str("provision: apt-get install -y tree\n").unwrap(),
        ..Default::default()
    };
    let mut input = claude_input(&sandbox);
    input.pack.toolchain = toolchain_at_commit(&[("flake.nix", "{ }"), ("flake.lock", "{}")]);
    let plan = plan_launch(&input).unwrap();
    let pack = &plan.pack.build;
    assert_eq!(
        step_labels(&plan),
        [
            "create the base machine",
            "start the base machine",
            "run provision",
            "add the guest user",
            "install Nix",
            "realise the default branch's nix develop shell",
            "stop the base machine",
            "pack the base machine",
        ]
    );
    // Provision runs after the base machine starts and before the guest
    // user is added, so a user provision creates for the uid is kept, not
    // refused as a duplicate.
    let provision = &pack.steps[2].invocation.args;
    assert!(has_pair(provision, ["-u", "0:0"]), "{provision:?}");
    assert_eq!(provision.last().unwrap(), "apt-get install -y tree");
    let install = pack.steps[4].invocation.args.join(" ");
    assert!(install.contains("-u 0:0"), "{install}");
    assert!(
        install.contains("install.determinate.systems/nix"),
        "{install}"
    );
    assert!(!install.contains("get.jetify.com"), "{install}");
    assert!(install.contains("chown -R 501:20 /nix"), "{install}");
    let realise = &pack.steps[5].invocation.args;
    assert!(
        realise.windows(2).any(|w| w == ["-u", "501:20"]),
        "{realise:?}"
    );
    // HOME stays the panes' /tmp: the passwd entry, not a HOME of its own,
    // is what lets Nix run as the user.
    assert!(
        realise.windows(2).any(|w| w == ["-e", "HOME=/tmp"]),
        "{realise:?}"
    );
    // A writable copy of the pack context in the guest's /tmp, which boot
    // wipes, so the copy never reaches the pack.
    let script = realise.last().unwrap();
    assert!(
        script.contains("cp -R /var/lib/workmux/pack-context /tmp/workmux-pack-context"),
        "{script}"
    );
    assert!(
        script.ends_with("nix develop path:/tmp/workmux-pack-context --command true"),
        "{script}"
    );
    assert!(pack.steps[5].warm_up, "the warm-up is best effort");
    assert!(
        pack.steps.iter().filter(|s| s.warm_up).count() == 1,
        "only the warm-up is"
    );
}

#[test]
fn test_a_devbox_toolchain_installs_devbox_and_its_packages() {
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.pack.toolchain = PackToolchain {
        kind: DetectedToolchain::Devbox,
        ..toolchain_at_commit(&[("devbox.json", "{}")])
    };
    let plan = plan_launch(&input).unwrap();
    let step = |label: &str| {
        plan.pack
            .build
            .steps
            .iter()
            .find(|s| s.label == label)
            .unwrap_or_else(|| panic!("{label}: {:?}", step_labels(&plan)))
    };
    let realise = step("realise the default branch's devbox shell");
    let args = &realise.invocation.args;
    assert!(has_pair(args, ["-u", "501:20"]), "{args:?}");
    let script = args.last().unwrap();
    assert!(
        script.contains("cd /tmp/workmux-pack-context && devbox install"),
        "{script}"
    );
    assert!(realise.warm_up);
    // Boot wipes /tmp, the guest's HOME, and Nix's lazy trees keep a flake
    // input only in Nix's cache, so the warm-up caches where the pack keeps
    // it.
    assert!(
        has_pair(args, ["-e", "XDG_CACHE_HOME=/var/cache/workmux-toolchain"]),
        "{args:?}"
    );

    let install = step("install Nix and Devbox");
    let script = install.invocation.args.last().unwrap();
    assert!(
        script.contains("chown -R 501:20 /var/cache/workmux-toolchain"),
        "{script}"
    );
    // Devbox's launcher downloads the real binary into $HOME/.cache, which
    // boot wipes, so each pane fetched it from github.com again. The pack
    // runs the launcher once, in a throwaway HOME, and keeps the binary it
    // fetched in the launcher's place.
    for fragment in [
        "https://get.jetify.com/devbox",
        "HOME=$launcher_home DEVBOX_LAUNCHER_DEBUG=1 /usr/local/bin/devbox",
        "install -m 0755 \"$devbox_bin\" /usr/local/bin/devbox",
        "rm -rf \"$launcher_home\"",
    ] {
        assert!(script.contains(fragment), "{fragment}: {script}");
    }
}

#[test]
fn test_each_pane_enters_its_own_worktrees_toolchain() {
    let sandbox = SandboxConfig::default();
    let cases = [
        (
            DetectedToolchain::None,
            "claude --dangerously-skip-permissions",
        ),
        (
            DetectedToolchain::Flake,
            "nix develop --command bash -c 'claude --dangerously-skip-permissions'",
        ),
    ];
    for (toolchain, expected) in cases {
        let mut input = claude_input(&sandbox);
        input.pack.toolchain = toolchain_at_commit(&[("flake.nix", "{}")]);
        input.toolchain = toolchain.clone();
        let plan = plan_launch(&input).unwrap();
        let command = plan.exec.args.last().unwrap();
        assert!(command.ends_with(expected), "{toolchain:?}: {command}");
        let has_nix_path = plan
            .exec
            .args
            .iter()
            .any(|a| a.starts_with("PATH=/nix/var/nix/profiles/default/bin:"));
        assert_eq!(has_nix_path, toolchain != DetectedToolchain::None);
        // The warm-up's caches, which hold the default branch's inputs.
        let cache = (toolchain != DetectedToolchain::None)
            .then(|| "/var/cache/workmux-toolchain".to_string());
        assert_eq!(exec_env(&plan, "XDG_CACHE_HOME"), cache, "{toolchain:?}");
    }
    // A toolchain the default branch lacks caches under HOME: the pack
    // makes its cache directory only with a toolchain of its own, and the
    // guest user couldn't make it under /var/cache.
    let mut input = claude_input(&sandbox);
    input.toolchain = DetectedToolchain::Devbox;
    let plan = plan_launch(&input).unwrap();
    assert!(
        plan.exec.args.last().unwrap().contains("devbox run -c"),
        "{:?}",
        plan.exec.args
    );
    assert_eq!(exec_env(&plan, "XDG_CACHE_HOME"), None);
}

#[test]
fn test_a_forced_toolchain_the_default_branch_lacks_installs_nix_and_warms_nothing() {
    // `toolchain: flake` with no flake.nix on the default branch: there is
    // no shell to warm, so no context to mount.
    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.pack.toolchain = toolchain_at_commit(&[]);
    let plan = plan_launch(&input).unwrap();
    let pack = &plan.pack.build;
    assert!(pack.context.is_none());
    assert!(!pack.steps[0].invocation.args.contains(&"-v".to_string()));
    assert_eq!(
        step_labels(&plan),
        [
            "create the base machine",
            "start the base machine",
            "add the guest user",
            "install Nix",
            "stop the base machine",
            "pack the base machine",
        ]
    );
}

/// Runs `smolvm` and panics with its output unless it succeeds.
fn smolvm(args: &[String]) -> String {
    let output = std::process::Command::new("smolvm")
        .args(args)
        .output()
        .expect("smolvm runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "smolvm {args:?}: {text}");
    text
}

/// Deletes the machine however the test ends.
struct MachineGuard(String);

impl Drop for MachineGuard {
    fn drop(&mut self) {
        let _ = std::process::Command::new("smolvm")
            .args(&delete_machine(&self.0).args)
            .output();
    }
}

#[test]
#[ignore = "boots a smol machine: needs smolvm and the alpine/git image"]
fn test_a_guest_commits_under_a_read_only_extra_mount_over_the_repository() {
    // The plan's mounts, in its order, on a real machine; an image with git
    // stands in for the pack.
    use crate::test_support::run_git;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("proj");
    let worktree = root.join("proj__worktrees/feat");
    std::fs::create_dir(&repo).unwrap();
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(
        &repo,
        &[
            &identity[..],
            &["commit", "-q", "--allow-empty", "-m", "init"],
        ]
        .concat(),
    );
    let worktree_arg = worktree.to_str().unwrap();
    run_git(
        &repo,
        &["worktree", "add", "-q", "-b", "feat", worktree_arg],
    );

    let sandbox = SandboxConfig::default();
    let mut input = claude_input(&sandbox);
    input.worktree = &worktree;
    input.pane_cwd = &worktree;
    input.machine = format!("wm-test-guest-commit-{}", std::process::id());
    input.agent_config_dir = None;
    input.claude_config_dir = None;
    input.git = crate::sandbox::smolvm::git::gather(&worktree).unwrap();
    input.extra_mounts = vec![Mount::at(&repo, true)];

    let machine = &input.machine;
    let _guard = MachineGuard(machine.clone());
    let mut create = words(&["machine", "create", "--name", machine, "-I", "alpine/git"]);
    for mount in boot_mounts(&input).unwrap() {
        create.extend(["-v".to_string(), mount.volume()]);
    }
    smolvm(&create);
    smolvm(&words(&["machine", "start", "--name", machine]));
    for mount in super::hot_mounts(&input).unwrap() {
        smolvm(&mount_add(machine, &mount).args);
    }
    let mut commit = words(&["machine", "exec", "--name", machine, "-u", "501:20"]);
    commit.extend(["-w".to_string(), worktree.display().to_string()]);
    commit.extend(words(&["-e", "HOME=/tmp", "--", "git"]));
    commit.extend(words(&identity));
    commit.extend(words(&["commit", "--allow-empty", "-m", "from the guest"]));
    smolvm(&commit);

    let log = crate::git::unattended_git(Some(&worktree))
        .unwrap()
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout), "from the guest\n");
}
