import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import picomatch from "picomatch";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

interface Step {
  id?: string;
  name: string;
  run?: string;
  uses?: string;
  "continue-on-error"?: boolean;
  if?: string;
  env?: Record<string, string>;
  with: Record<string, string>;
}

interface Job {
  needs: string;
  if: string;
  "runs-on": string;
  steps: Step[];
}

const root = path.resolve(__dirname, "../..");
const workflow = parse(
  readFileSync(path.join(root, ".github/workflows/ci.yml"), "utf8"),
) as {
  on: Record<
    "pull_request" | "push",
    { branches: string[]; "paths-ignore": string[] }
  >;
  jobs: {
    changes: { outputs: Record<string, string>; steps: Step[] };
    frontend: Job;
    backend: Job & { strategy: { matrix: { os: string[] } } };
    "backend-windows-wsl2": Job;
  };
};
const filterStep = workflow.jobs.changes.steps.find((s) => s.id === "filter")!;
const filters = parse(filterStep.with.filters) as Record<string, string[]>;
const { changes, frontend, backend } = workflow.jobs;
const wsl = workflow.jobs["backend-windows-wsl2"];

// Remote filters PRs by area. Every non-ignored push to main runs all jobs.
// Check the filters and the job gates independently.
function scopeFor(files: string[]) {
  return Object.fromEntries(
    Object.entries(filters).map(([area, patterns]) => [
      area,
      files.some(picomatch(patterns, { dot: true })),
    ]),
  );
}

const ordinaryBackend = ["src-tauri/src/proxy/thinking_optimizer.rs"];

describe("CI backend scope", () => {
  it.each(["push", "pull_request"] as const)(
    "%s targets main and ignores only documentation changes",
    (event) => {
      expect(workflow.on[event]).toEqual({
        branches: ["main"],
        "paths-ignore": ["README*.md", "docs/**", "AGENTS.md"],
      });
    },
  );

  it("publishes path filter outputs and checks out push history", () => {
    expect(changes.steps[0]).toMatchObject({
      uses: "actions/checkout@v6",
      if: "github.event_name == 'push'",
    });
    expect(filterStep.uses).toMatch(/^dorny\/paths-filter@[a-f0-9]{40}$/);
    expect(filterStep.if).toBeUndefined();
    expect(changes.outputs).toEqual({
      frontend: "${{ steps.filter.outputs.frontend }}",
      backend: "${{ steps.filter.outputs.backend }}",
    });
  });

  it.each([
    ["frontend", frontend, "frontend"],
    ["backend", backend, "backend"],
    ["WSL2", wsl, "backend"],
  ] as const)("gates %s only on PRs using the correct area", (_, job, area) => {
    expect(job.needs).toBe("changes");
    expect(job.if).toBe(
      `github.event_name != 'pull_request' || needs.changes.outputs.${area} == 'true'`,
    );
  });

  it("selects both jobs for mixed changes", () => {
    expect(scopeFor([...ordinaryBackend, "src/App.tsx"])).toEqual({
      frontend: true,
      backend: true,
    });
  });

  it.each([
    ...ordinaryBackend,
    "src-tauri/src/lib.rs",
    "src-tauri/src/claude_desktop_config.rs",
    "src-tauri/src/services/dsh_account.rs",
    "src-tauri/build.rs",
    "rust-toolchain.toml",
    "src-tauri/tests/integration/profile_roundtrip.rs",
    "src-tauri/.config/nextest.toml",
    "src-tauri/Info.plist",
  ])("selects the backend matrix and WSL2 for PR %s", (file) => {
    expect(scopeFor([file])).toEqual({ frontend: false, backend: true });
  });

  it.each([
    "src-tauri/Cargo.toml",
    "src-tauri/Cargo.lock",
    "src-tauri/tauri.conf.json",
    ".github/workflows/ci.yml",
    ".github/workflows/release.yml",
  ])("selects frontend and backend checks for PR %s", (file) => {
    expect(scopeFor([file])).toEqual({ frontend: true, backend: true });
  });

  it.each([
    "src/App.tsx",
    "tests/fixtures/mcp_connectivity_server.rs",
    "tests/config/ciWorkflow.test.ts",
    "package.json",
    "pnpm-lock.yaml",
    "release-identity.json",
    "release-legacy-boundary.json",
    "scripts/release-identity.mjs",
  ])("selects only the frontend checks for PR %s", (file) => {
    expect(scopeFor([file])).toEqual({ frontend: true, backend: false });
  });
});

function requiredStep(job: Job, name: string) {
  const step = job.steps.find((s) => s.name === name);
  expect(step, name).toBeDefined();
  expect(step?.if, name).toBeUndefined();
  expect(step?.["continue-on-error"], name).not.toBe(true);
  return step!;
}

describe("Remote CI checks", () => {
  it.each([
    ["Verify fork release identity", "node scripts/release-identity.mjs"],
    ["TypeScript type check", "pnpm typecheck"],
    ["Check formatting", "pnpm format:check"],
    ["Unit tests", "pnpm test:unit"],
    ["Script tests", "pnpm test:scripts"],
  ])("requires %s on frontend changes", (name, command) => {
    expect(requiredStep(frontend, name).run).toBe(command);
  });

  it("runs formatting, clippy and all Rust tests on every platform", () => {
    expect(backend["runs-on"]).toBe("${{ matrix.os }}");
    expect(backend.strategy.matrix.os).toEqual([
      "ubuntu-22.04",
      "windows-latest",
      "macos-latest",
    ]);
    expect(requiredStep(backend, "Check Rust formatting").run).toBe(
      "cargo fmt --check --manifest-path src-tauri/Cargo.toml",
    );
    expect(requiredStep(backend, "Clippy").run).toBe(
      "cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings",
    );
    expect(requiredStep(backend, "Run tests").run).toBe(
      "cargo test --manifest-path src-tauri/Cargo.toml -- --test-threads=1",
    );
  });

  it("prepares a WSL home but compiles with native Windows temp paths", () => {
    expect(wsl["runs-on"]).toBe("windows-2025");
    expect(requiredStep(wsl, "Setup WSL2").with).toMatchObject({
      distribution: "Ubuntu-24.04",
      "wsl-version": 2,
    });
    const setup = requiredStep(wsl, "Prepare WSL2-backed test environment");
    expect(setup.run).toContain("CC_SWITCH_TEST_HOME=$testHome");
    expect(setup.run).toContain("CC_SWITCH_WSL_TEST_TEMP=$testTemp");
    const build = requiredStep(wsl, "Compile backend tests with native temp");
    expect(build.env).toEqual({
      TEMP: "${{ runner.temp }}",
      TMP: "${{ runner.temp }}",
    });
    expect(build.run).toContain("--no-run --message-format=json");
    expect(build.run).toContain("CC_SWITCH_TEST_EXE=$testBinary");
  });

  it.each([
    [
      "Run Windows-to-WSL2 filesystem contract",
      "config::tests::atomic_write_replaces_existing_wsl_unc_file",
    ],
    [
      "Run Hermes live WAL reads inside WSL2",
      "session_manager::providers::hermes::tests::wsl2_live_wal_readonly_reference",
    ],
  ])("%s fails on missing or failing tests", (name, test) => {
    const { run } = requiredStep(wsl, name);
    expect(run).toContain(`$testName = "${test}"`);
    expect(run).toContain("$env:CC_SWITCH_TEST_EXE --list --ignored");
    expect(run).toMatch(/\$testList -notcontains [^}]+[\s\S]*?throw /);
    expect(run).toContain(
      "& $env:CC_SWITCH_TEST_EXE $testName --ignored --exact --nocapture",
    );
    expect(run?.match(/exit \$LASTEXITCODE/g)).toHaveLength(2);
  });
});

function rustFiles(dir: string): string[] {
  return readdirSync(path.join(root, dir), { withFileTypes: true }).flatMap(
    (entry) => {
      const file = `${dir}/${entry.name}`;
      return entry.isDirectory()
        ? rustFiles(file)
        : file.endsWith(".rs")
          ? [file]
          : [];
    },
  );
}

describe("CI platform path coverage", () => {
  const sources = [
    ...rustFiles("src-tauri/src"),
    ...rustFiles("src-tauri/tests"),
  ].map((file) => ({
    file,
    source: readFileSync(path.join(root, file), "utf8"),
  }));

  it("covers Rust-only PRs, including new modules", () => {
    const matches = picomatch(filters.backend, { dot: true });
    expect(matches("src-tauri/src/new_platform_module.rs")).toBe(true);
    expect(sources.filter(({ file }) => !matches(file))).toEqual([]);
  });

  it("covers existing macOS code even when a diff does not include its cfg", () => {
    const matches = picomatch(filters.backend, { dot: true });
    const platform =
      /target_os\s*=\s*"macos"|target_vendor\s*=\s*"apple"|std::os::macos/;
    const uncovered = sources
      .filter(({ source }) => platform.test(source))
      .map(({ file }) => file)
      .filter((file) => !matches(file));
    expect(uncovered).toEqual([]);
  });
});
