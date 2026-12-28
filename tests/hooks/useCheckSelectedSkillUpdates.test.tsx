import type { PropsWithChildren } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { useCheckSelectedSkillUpdates } from "@/hooks/useSkills";
import type { ManagementTarget } from "@/lib/api/remote";
import type { SkillUpdateCheckResult } from "@/lib/api/skills";

const checkUpdatesMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/skills", () => ({
  skillsApi: { checkUpdates: checkUpdatesMock },
}));

const updatesKey = ["skills", "updates", "local"];
const remoteTarget: ManagementTarget = {
  type: "remote",
  profile: {
    id: "remote-1",
    name: "Remote 1",
    host: "192.0.2.10",
    port: 22,
    username: "tester",
    authMethod: { type: "sshAgent" },
    helperPath: "helper",
    createdAt: 1,
    updatedAt: 1,
  },
  secret: { password: "secret" },
};
const alpha = { id: "alpha", name: "Alpha", remoteHash: "a" };
const beta = { id: "beta", name: "Beta", remoteHash: "b" };

const checkSelected = async (
  queryClient: QueryClient,
  ids: string[],
  target: ManagementTarget = { type: "local" },
) => {
  const { result } = renderHook(() => useCheckSelectedSkillUpdates(target), {
    wrapper: ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    ),
  });
  await act(async () => {
    await result.current.mutateAsync(ids);
  });
};

it("adds the found updates to the last full check and keeps its time", async () => {
  const queryClient = new QueryClient();
  queryClient.setQueryData<SkillUpdateCheckResult>(
    updatesKey,
    { updates: [alpha], failures: [] },
    { updatedAt: 1000 },
  );
  checkUpdatesMock.mockResolvedValueOnce({ updates: [beta], failures: [] });

  await checkSelected(queryClient, ["beta"]);

  expect(checkUpdatesMock).toHaveBeenCalledWith(["beta"], { type: "local" });
  expect(queryClient.getQueryState(updatesKey)).toMatchObject({
    data: { updates: [alpha, beta], failures: [] },
    dataUpdatedAt: 1000,
  });
});

it("replaces the unreadable state of the checked repositories only", async () => {
  const queryClient = new QueryClient();
  const failureOf = (name: string) => ({
    owner: "owner",
    name,
    branch: "main",
    error: "offline",
  });
  queryClient.setQueryData(
    ["skills", "installed", "local"],
    [
      { id: "beta", repoOwner: "owner", repoName: "readable-again" },
      { id: "gamma", repoOwner: "owner", repoName: "newly-unreadable" },
    ],
  );
  queryClient.setQueryData<SkillUpdateCheckResult>(updatesKey, {
    updates: [],
    failures: [failureOf("readable-again"), failureOf("unchecked")],
  });
  checkUpdatesMock.mockResolvedValueOnce({
    updates: [beta],
    failures: [failureOf("newly-unreadable")],
  });

  await checkSelected(queryClient, ["beta", "gamma"]);

  expect(
    queryClient.getQueryData<SkillUpdateCheckResult>(updatesKey)?.failures,
  ).toEqual([failureOf("unchecked"), failureOf("newly-unreadable")]);
});

it("does not present a selected check as a full check", async () => {
  const queryClient = new QueryClient();
  checkUpdatesMock.mockResolvedValueOnce({ updates: [beta], failures: [] });

  await checkSelected(queryClient, ["beta"]);

  expect(queryClient.getQueryState(updatesKey)).toMatchObject({
    data: { updates: [beta], failures: [] },
    dataUpdatedAt: 0,
  });
});

it("checks selected Skills through the selected remote target and updates only its cache", async () => {
  const queryClient = new QueryClient();
  const remoteUpdatesKey = ["skills", "updates", "remote:remote-1"];
  queryClient.setQueryData(
    ["skills", "installed", "remote:remote-1"],
    [{ id: "beta", repoOwner: "owner", repoName: "repo" }],
  );
  queryClient.setQueryData<SkillUpdateCheckResult>(
    remoteUpdatesKey,
    { updates: [alpha], failures: [] },
    { updatedAt: 1000 },
  );
  checkUpdatesMock.mockResolvedValueOnce({ updates: [beta], failures: [] });

  await checkSelected(queryClient, ["beta"], remoteTarget);

  expect(checkUpdatesMock).toHaveBeenCalledWith(["beta"], remoteTarget);
  expect(queryClient.getQueryState(remoteUpdatesKey)).toMatchObject({
    data: { updates: [alpha, beta], failures: [] },
    dataUpdatedAt: 1000,
  });
  expect(
    queryClient.getQueryData(["skills", "updates", "local"]),
  ).toBeUndefined();
});
