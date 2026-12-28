import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { skillsApi } from "@/lib/api/skills";
import type { ManagementTarget } from "@/lib/api/remote";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const remote = {
  type: "remote",
  profile: {
    id: "skills-test",
    name: "Test host",
    host: "example.invalid",
    port: 22,
    username: "tester",
    authMethod: { type: "password" },
    helperPath: "/bin/helper",
    createdAt: 0,
    updatedAt: 0,
  },
  secret: { password: "test-only" },
} satisfies ManagementTarget;

describe("Skill repository commands", () => {
  it("keeps the private host and selected connection on every remote command", async () => {
    const { profile, secret } = remote;
    const repo = {
      host: "git.example.invalid:8443",
      owner: "org/team",
      name: "private",
      branch: "main",
      enabled: true,
    };
    const { owner, name } = repo;
    vi.mocked(invoke).mockClear();
    await skillsApi.addRepo(repo, remote);
    await skillsApi.getRepos(remote);
    await skillsApi.discoverAvailable(false, remote);
    await skillsApi.removeRepo(owner, name, remote);
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["remote_add_skill_repo", { profile, repo, secret }],
      ["remote_get_skill_repos", { profile, secret }],
      ["remote_discover_available_skills", { profile, secret }],
      ["remote_remove_skill_repo", { profile, owner, name, secret }],
    ]);
  });

  it("routes missing records and selected update checks without mixing hosts", async () => {
    const { profile, secret } = remote;
    const ids = ["first", "second"];
    vi.mocked(invoke).mockClear();
    await skillsApi.getMissing(remote);
    await skillsApi.removeMissing(ids, remote);
    await skillsApi.checkUpdates(ids, remote);
    await skillsApi.checkUpdates(undefined, remote);
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["remote_get_missing_skills", { profile, secret }],
      ["remote_remove_missing_skills", { profile, ids, secret }],
      ["remote_check_skill_updates", { profile, ids, secret }],
      ["remote_check_skill_updates", { profile, ids: undefined, secret }],
    ]);
    vi.mocked(invoke).mockClear();
    await skillsApi.getMissing();
    await skillsApi.removeMissing(ids);
    await skillsApi.checkUpdates(ids);
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["get_missing_skills"],
      ["remove_missing_skills", { ids }],
      ["check_skill_updates", { ids }],
    ]);
  });

  it("forwards local refresh mode and uses the local single-repository command", async () => {
    vi.mocked(invoke).mockClear();
    await skillsApi.discoverAvailable();
    await skillsApi.discoverAvailable(true);
    await skillsApi.discoverRepo("org/team", "private");
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["discover_available_skills", { forceRefresh: false }],
      ["discover_available_skills", { forceRefresh: true }],
      ["discover_repo_skills", { owner: "org/team", name: "private" }],
    ]);
  });
});
