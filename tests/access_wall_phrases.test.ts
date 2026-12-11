import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

test("ACCESS_WALL_PHRASES carries the imozuru wall and challenge phrases, including a Chinese one", () => {
  const src = readFileSync("src/fetch/converter.rs", "utf8");
  const block = src.match(/const ACCESS_WALL_PHRASES[^=]*=\s*\[([\s\S]*?)\];/);
  expect(block).not.toBeNull();
  const phrases = [...block![1].matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1]);
  const chinese = phrases.filter((p) => /\p{Script=Han}/u.test(p) && !/[\p{Script=Hiragana}\p{Script=Katakana}]/u.test(p));
  expect(chinese.length).toBeGreaterThan(0);
  expect(phrases.length).toBeGreaterThan(4);
});
