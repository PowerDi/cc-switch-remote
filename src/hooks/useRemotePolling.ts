import { useLayoutEffect, useSyncExternalStore } from "react";
import { focusManager } from "@tanstack/react-query";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import type { ManagementTarget } from "@/lib/api/remote";

// Let short-lived monitoring continue while the user is working. Stop passive
// refreshes before the backend's five-minute SSH inactivity deadline. Neither
// reading session status nor the results of a poll count as user interaction.
const POLL_GRACE_MS = 60_000;
const listeners = new Set<() => void>();
let pollingHost: string | null | undefined;

function publish(host: string | null | undefined) {
  if (host === pollingHost) return;
  pollingHost = host;
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Owned by the desktop shell, once per window. No connection or secret is stored. */
export function useRemotePollingOwner(
  target: ManagementTarget,
  revision: number,
) {
  const host = target.type === "remote" ? target.profile.id : null;
  useLayoutEffect(() => {
    if (host === null) {
      publish(null);
      return () => publish(undefined);
    }
    let timer: number | undefined;
    const pause = () => {
      window.clearTimeout(timer);
      publish(null);
    };
    const resume = () => {
      if (!focusManager.isFocused()) return pause();
      window.clearTimeout(timer);
      publish(host);
      timer = window.setTimeout(pause, POLL_GRACE_MS);
    };
    const events = ["pointerdown", "wheel", "keydown"] as const;
    for (const event of events)
      window.addEventListener(event, resume, { passive: true });
    const offFocus = subscribeWindowFocus(resume);
    const offVisibility = focusManager.subscribe((visible) =>
      visible ? resume() : pause(),
    );
    resume();
    return () => {
      window.clearTimeout(timer);
      for (const event of events) window.removeEventListener(event, resume);
      offFocus();
      offVisibility();
      publish(undefined);
    };
  }, [host, revision]);
}

/** Only gates periodic work, never manual refetches, mutations or login polling. */
export function useRemotePollingAllowed(target: ManagementTarget): boolean {
  return useSyncExternalStore(
    subscribe,
    () =>
      target.type === "local" ||
      pollingHost === undefined ||
      pollingHost === target.profile.id,
  );
}
