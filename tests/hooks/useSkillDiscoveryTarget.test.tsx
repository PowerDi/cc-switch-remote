import type { PropsWithChildren } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  useDiscoverableSkills,
  useDiscoverableSkillsFailures,
  useRefreshDiscoverableSkills,
  useSkillRepos,
  useRefreshSkillRepos,
  useAddSkillRepo,
  useSkillRepoTokens,
  useSearchSkillsSh,
  useRefreshLocalSkillMetadata,
} from "@/hooks/useSkills";
import { writeLocalCache } from "@/lib/localCache";
import type { ManagementTarget } from "@/lib/api/remote";
import type { SkillDiscoveryResult } from "@/lib/api/skills";
const {
  discover,
  getRepos,
  addRepo,
  discoverRepo,
  getRepoTokens,
  searchSkillsSh,
  refreshLocalMetadata,
} = vi.hoisted(() => ({
  discover: vi.fn(),
  getRepos: vi.fn(),
  addRepo: vi.fn(),
  discoverRepo: vi.fn(),
  getRepoTokens: vi.fn(),
  searchSkillsSh: vi.fn(),
  refreshLocalMetadata: vi.fn(),
}));
vi.mock("@/lib/api/skills", () => ({
  skillsApi: {
    discoverAvailable: discover,
    getRepos,
    addRepo,
    discoverRepo,
    getRepoTokens,
    searchSkillsSh,
    refreshLocalMetadata,
  },
}));
const local: ManagementTarget = { type: "local" };
const remote: ManagementTarget = {
  type: "remote",
  profile: {
    id: "a",
    name: "A",
    host: "192.0.2.20",
    port: 22,
    username: "tester",
    authMethod: { type: "sshAgent" },
    helperPath: "/bin/helper",
    createdAt: 0,
    updatedAt: 0,
  },
};
const report = (name: string): SkillDiscoveryResult => ({
  skills: [
    {
      key: name,
      name,
      description: name,
      directory: name,
      repoOwner: "owner",
      repoName: "repo",
      repoBranch: "main",
    },
  ],
  failures: [{ owner: "o", name: "r", branch: "main", error: name }],
});
const clients: QueryClient[] = [];
function wrapper() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  clients.push(client);
  return ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}
beforeEach(() => {
  discover.mockReset();
  getRepos.mockReset().mockResolvedValue([]);
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  clients.splice(0).forEach((client) => client.clear());
});

describe("Skills discovery target isolation", () => {
  it("refreshes and adds a private repo on the selected host without invoking local operations", async () => {
    const localReport = report("private-local");
    writeLocalCache("skills.discoverable.v1", localReport);
    const repo = {
      host: "git.example.com",
      owner: "owner",
      name: "repo",
      branch: "main",
      enabled: true,
    };
    const found = { ...report("remote").skills[0], repoHost: repo.host };
    discover.mockResolvedValue({
      skills: [found],
      failures: report("other").failures,
    });
    const { result } = renderHook(
      () => ({
        list: useDiscoverableSkills(remote),
        repos: useSkillRepos(remote),
        refresh: useRefreshDiscoverableSkills(remote),
        refreshRepos: useRefreshSkillRepos(remote),
        add: useAddSkillRepo(remote),
        tokens: useSkillRepoTokens(false),
        metadata: useRefreshLocalSkillMetadata(false),
        search: useSearchSkillsSh("claude", 20, 0, remote),
      }),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.list.data).toEqual([found]));
    await act(async () => {
      await result.current.refresh();
      await result.current.refreshRepos();
    });
    expect(discover.mock.calls).toEqual([
      [false, remote],
      [false, remote],
    ]);
    expect(getRepos.mock.calls).toEqual([[remote], [remote]]);
    await act(async () => {
      expect(await result.current.add.mutateAsync(repo)).toEqual({
        skills: [found],
        failures: [],
      });
    });
    expect(addRepo).toHaveBeenCalledWith(repo, remote);
    expect(discover).toHaveBeenCalledTimes(3);
    for (const fn of [
      discoverRepo,
      getRepoTokens,
      searchSkillsSh,
      refreshLocalMetadata,
    ])
      expect(fn).not.toHaveBeenCalled();
    expect(
      JSON.parse(
        localStorage.getItem("cc-switch-cache:skills.discoverable.v1")!,
      ),
    ).toEqual(localReport);
  });

  it("a successful remote read does not mark the local persistent cache as revalidated", async () => {
    const stale = report("stale-local");
    writeLocalCache("skills.discoverable.v1", stale);
    discover.mockImplementation(
      (_force: boolean, target: ManagementTarget = local) =>
        Promise.resolve(report(target.type)),
    );
    const { result, rerender } = renderHook(
      ({ target }) => useDiscoverableSkills(target),
      {
        wrapper: wrapper(),
        initialProps: { target: remote as ManagementTarget },
      },
    );
    await waitFor(() =>
      expect(result.current.data).toEqual(report("remote").skills),
    );
    expect(
      JSON.parse(
        localStorage.getItem("cc-switch-cache:skills.discoverable.v1")!,
      ),
    ).toEqual(stale);
    rerender({ target: local });
    await waitFor(() => expect(discover).toHaveBeenCalledWith(false));
    await waitFor(() =>
      expect(result.current.data).toEqual(report("local").skills),
    );
  });

  it("does not carry a previous remote report into a local query's placeholder", async () => {
    discover.mockImplementation(
      (_force: boolean, target: ManagementTarget = local) =>
        target.type === "remote"
          ? Promise.resolve(report("remote"))
          : new Promise(() => {}),
    );
    const { result, rerender } = renderHook(
      ({ target }) => useDiscoverableSkills(target),
      {
        wrapper: wrapper(),
        initialProps: { target: remote as ManagementTarget },
      },
    );
    await waitFor(() =>
      expect(result.current.data).toEqual(report("remote").skills),
    );
    rerender({ target: local });
    expect(result.current.data).toBeUndefined();
  });

  it("remote skills and failures share one request without reading or writing the local cache", async () => {
    writeLocalCache("skills.discoverable.v1", report("local-only"));
    let release!: (result: SkillDiscoveryResult) => void;
    discover.mockImplementation(
      () =>
        new Promise<SkillDiscoveryResult>((resolve) => {
          release = resolve;
        }),
    );
    const { result } = renderHook(
      () => ({
        skills: useDiscoverableSkills(remote),
        failures: useDiscoverableSkillsFailures(remote),
      }),
      { wrapper: wrapper() },
    );
    expect(result.current.skills.data).toBeUndefined();
    expect(result.current.failures.data).toBeUndefined();
    await act(async () => {
      release(report("remote"));
    });
    await waitFor(() =>
      expect(result.current.skills.data).toEqual(report("remote").skills),
    );
    expect(result.current.failures.data).toEqual(report("remote").failures);
    expect(discover).toHaveBeenCalledTimes(1);
    expect(discover).toHaveBeenCalledWith(false, remote);
    expect(
      JSON.parse(
        localStorage.getItem("cc-switch-cache:skills.discoverable.v1")!,
      ),
    ).toEqual(report("local-only"));
  });
});
