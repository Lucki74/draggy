import { expect, it } from "vitest";
import { LOGOS as ALL } from "../providers/logos";
import { modelLogo } from "../providers/modelLogo";
import { LOGOS } from "../remote/ui/noServerLogos";

it("keeps every logo a model's name can lead to in the page for phones", () => {
  const ofModels = Object.keys(ALL).filter((path) => {
    const name = path.replace(/^.*\/|\.\w+$/g, "");
    return modelLogo(name) === name;
  });
  expect(ofModels.length).toBeGreaterThan(30);
  expect(ofModels.filter((path) => !LOGOS[path])).toEqual([]);
  expect(LOGOS["./icons/localai.svg"]).toBeUndefined();
});
