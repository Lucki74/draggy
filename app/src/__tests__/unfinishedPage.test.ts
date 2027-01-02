// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { labelOf } from "../chat/drawing/labels";
import { readPage } from "../chat/drawing/unfinished";

/** A page whose end is not written yet: what is whole in it, and what is being made. */

const open = (source: string) => {
  const reading = readPage(source, true)!;
  return [...reading.page.body.querySelectorAll("*")].filter((element) => reading.isOpen(element)).map((element) => element.localName);
};

describe("an unfinished page", () => {
  it.each([
    ["<div><h2>Tip</h2><p>One", ["div", "p"]],
    ["<div><h2>Tip</h2><p>One</p>", ["div"]],
    ["<table><tr><td>a</td><td>b", ["table", "tbody", "tr", "td"]],
    ["<table><tbody><tr><td>a</td></tr>", ["table", "tbody"]],
    ['<svg><g><rect width="1"/><rect wid', ["svg", "g"]],
    ["<ul><li>a<li>b", ["ul", "li"]],
    ["<p>5 &lt; 6 &am", ["p"]],
    ['<div data-x="a > b"><b', ["div"]],
  ])("%s", (source, expected) => {
    expect(open(source)).toEqual(expected);
  });

  it("leaves out half a tag and half a character, and leaves no mark behind", () => {
    for (const source of ["<p>a &am", "<p>a <b", "<p>a </", '<p>a <b class="x']) expect(readPage(source, true)!.page.body.innerHTML).toBe("<p>a </p>");
    expect(readPage("<style>.a{color:red}.b{", true)!.page.documentElement.outerHTML).not.toContain("draggy-end");
    expect(readPage("<textarea>one", true)!.page.querySelector("textarea")!.value).toBe("one");
  });

  it("has nothing open once it is whole", () => {
    const reading = readPage("<div><p>One", false)!;
    expect([...reading.page.querySelectorAll("*")].some((element) => reading.isOpen(element))).toBe(false);
  });
});

describe("what is being made", () => {
  it.each([
    ["", "htmlMakesStart"],
    ["<!doctype html><html><head><title>x</title>", "htmlMakesStart"],
    ["<style>.a{", "htmlMakesLook"],
    ["<h1>Ti", "htmlMakesHeading"],
    ["<h1>Tip</h1><h2>Mo", "htmlMakesText"],
    ["<h1>Tip</h1><p>Te", "htmlMakesText"],
    ["<div>", "htmlMakesParts"],
    ['<input type="range">', "htmlMakesSliders"],
    ['<label><input type="checkbox"> a', "htmlMakesChoices"],
    ["<label>Name <input>", "htmlMakesFields"],
    ["<button>Go", "htmlMakesButtons"],
    ["<table><tr><td>a", "htmlMakesTable"],
    ["<ul><li>a", "htmlMakesList"],
    ["<svg><text>a", "htmlMakesDrawing"],
    ['<canvas id="chart">', "htmlMakesChart"],
    ['<button>Go</button><div class="out"></div><script>x', "htmlMakesWork"],
    ["<button>Go</button><script>x()</script>\n", "htmlMakesWork"],
    ["<head><style>.a{}</style></head><body>", "htmlMakesLook"],
    ['<h1>a</h1><svg id="chart"></svg><script>x', "htmlMakesChart"],
    ['<head><script src="a.js"></script><style>.a{', "htmlMakesLook"],
    ["<script>var a = 1", "htmlMakesStart"],
  ])("%s is %s", (source, label) => {
    expect(labelOf(readPage(source, true)!)).toBe(label);
  });
});
