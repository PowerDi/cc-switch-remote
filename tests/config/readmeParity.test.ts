import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

// Remote maintains an English overview and three long-form translations.
const ROOT = path.resolve(__dirname, "../..");

const READMES = [
  ["README.md", "English"],
  ["README_ZH.md", "中文"],
  ["README_JA.md", "日本語"],
  ["README_DE.md", "Deutsch"],
] as const;

// The Chinese edition uses regional sponsor links and banners.
const REGIONAL_SPONSOR_VARIANTS = new Set(["README_ZH.md"]);

const read = (file: string) => readFileSync(path.join(ROOT, file), "utf8");

const headingLevels = (text: string) =>
  [...text.matchAll(/^(#{1,4}) /gm)].map((m) => m[1].length);

const sponsorSection = (text: string) => {
  const start = text.search(/^## ❤️/m);
  if (start < 0) return "";
  const next = text.slice(start + 3).search(/^## /m);
  return text.slice(start, start + 3 + next);
};

const htmlLinks = (text: string) =>
  [...text.matchAll(/(?:href|src)="([^"]+)"/g)].map((m) => m[1]);

const sponsorRows = (text: string) =>
  (sponsorSection(text).match(/<tr>/g) ?? []).length;

const japanese = read("README_JA.md");
const repo = "https://github.com/PowerDi/cc-switch-remote";

describe.each(READMES)("%s", (file) => {
  it("exists", () => {
    expect(existsSync(path.join(ROOT, file))).toBe(true);
  });

  const text = existsSync(path.join(ROOT, file)) ? read(file) : "";

  it("identifies the fork and links its releases", () => {
    expect(text).toMatch(/^# CC Switch Remote$/m);
    expect(text).toContain(`[PowerDi/cc-switch-remote](${repo})`);
    expect(text).toContain(`](${repo}/releases)`);
    expect(text).toContain(`](${repo}/releases/latest)`);
    expect(text).toContain("`upstream-main`");
    expect(text).not.toMatch(
      /github\.com\/(farion1231|xiaoY233)\/[^/]+\/releases/,
    );
  });

  it("links the fork documentation from its language switcher", () => {
    const switcher = text
      .split(/\r?\n/)
      .find(
        (line) => line.includes("(CHANGELOG.md)") && line.includes("README"),
      );
    expect(switcher, "language switcher line").toBeDefined();
    if (file === "README.md") {
      expect(switcher).toBe(
        `[Download](${repo}/releases/latest) | [Changelog](CHANGELOG.md) | [User Manual](docs/user-manual/en/README.md) | [中文文档](README_ZH.md)`,
      );
      return;
    }
    for (const [other, name] of READMES) {
      if (other === file) {
        expect(switcher).toContain(name);
        expect(switcher).not.toContain(`(${other})`);
      } else {
        expect(switcher).toContain(`[${name}](${other})`);
      }
    }
  });

  it("keeps the fork's heading structure", () => {
    if (file === "README.md") {
      expect([...text.matchAll(/^## (.+)$/gm)].map((m) => m[1])).toEqual([
        "Project Direction",
        "What It Manages",
        "Remote Management",
        "Download",
        "Data Model",
        "Release Model",
        "Development",
        "Repository Layout",
        "Upstream Sync",
        "License",
      ]);
      expect(text).toContain(`${repo}/releases/tag/remote-helper-latest`);
      return;
    }
    // Only the German and Japanese editions include macOS installation.
    const reference =
      file === "README_ZH.md"
        ? japanese.replace(/^### macOS .*$/m, "")
        : japanese;
    expect(headingLevels(text)).toEqual(headingLevels(reference));
  });

  it("keeps the reviewed sponsor table size", () => {
    expect(sponsorRows(text)).toBe(file === "README.md" ? 0 : 29);
  });

  if (!REGIONAL_SPONSOR_VARIANTS.has(file)) {
    it("keeps the reviewed HTML links and images in order", () => {
      const links = htmlLinks(text);
      expect(links).toHaveLength(file === "README.md" ? 0 : 96);
      expect(links).toEqual(file === "README.md" ? [] : htmlLinks(japanese));
    });
  }
});
