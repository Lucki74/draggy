import { describe, expect, it } from "vitest";
import { asksForCode } from "../chat/asksForCode";

describe("a message that asks for code", () => {
  it.each([
    "How do I make a table in HTML?",
    "Give me the code for a login form",
    "What does <label for> do?",
    "An HTML form I can paste into my website",
    "Comment faire un tableau en HTML ?",
    "Dame el código de un formulario",
    "Покажи код таблицы",
  ])("is known by its words: %s", (message) => expect(asksForCode(message)).toBe(true));

  it.each([
    "No, use HTML",
    "Make me a calculator in HTML",
    "Show my training week as a table with buttons",
    "A card with the discount code SPRING",
    "Une calculatrice en HTML, s'il te plaît",
    "Сделай калькулятор в HTML",
  ])("is not one that wants to see something: %s", (message) => expect(asksForCode(message)).toBe(false));
});
