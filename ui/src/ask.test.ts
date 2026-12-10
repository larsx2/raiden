import { describe, expect, it } from "vitest";
import { MODES } from "../../extensions/index";
import {
  ageLabel,
  findable,
  hiddenLabel,
  madeBy,
  matchesAnswer,
  modelLabel,
  modeOfTag,
  sent,
  titleOf,
} from "./ask";

describe("context tags", () => {
  it("sends a tag's kind, label and text, and nothing else it carries", () => {
    const tag = { kind: "pulls", label: "Open pull requests", text: "fernhill/beacon #1" };
    const carried = { ...tag, urls: ["https://example.com"] };
    expect(sent([carried])).toEqual([tag]);
  });

  it("finds the mode that made a tag by its kind, whichever mode is entered", () => {
    const pulls = { id: "pulls-mode", attachmentKind: "pulls" };
    const chat = { id: "chat-mode", attachmentKind: "messages" };
    const modes = [pulls, chat];
    expect(modeOfTag({ kind: "pulls" }, modes)).toBe(pulls);
    expect(modeOfTag({ kind: "messages" }, modes)).toBe(chat);
    expect(modeOfTag({ kind: "mail" }, modes)).toBeUndefined();
  });

  it("gives every mode an attachment kind of its own", () => {
    const kinds = MODES.map((mode) => mode.attachmentKind);
    expect(kinds.every(Boolean)).toBe(true);
    expect(new Set(kinds).size).toBe(kinds.length);
  });
});

describe("hidden secrets", () => {
  it("counts what was hidden in plain words", () => {
    expect(hiddenLabel({})).toBeNull();
    expect(hiddenLabel({ openai_api_key: 1 })).toBe("1 API key hidden");
    expect(hiddenLabel({ openai_api_key: 1, stripe_secret_key: 1 })).toBe("2 API keys hidden");
    expect(hiddenLabel({ postgres_password: 1 })).toBe("1 connection string hidden");
    expect(hiddenLabel({ github_token: 2, openai_api_key: 1 })).toBe("3 secrets hidden");
  });
});

describe("model names", () => {
  it("reads model ids the way the footer shows them", () => {
    expect(modelLabel("claude-haiku-4-5-20251001", "Claude")).toBe("Claude Haiku 4.5");
    expect(modelLabel("haiku", "Claude")).toBe("Claude Haiku");
    expect(modelLabel("Claude Sonnet 5.5", "Claude")).toBe("Claude Sonnet 5.5");
    expect(modelLabel("gpt-6-luna", "ChatGPT")).toBe("GPT-6-Luna");
    expect(modelLabel("gpt-5.1-codex", "ChatGPT")).toBe("GPT-5.1-Codex");
    expect(modelLabel("", "ChatGPT")).toBe("ChatGPT");
  });

  it("tells which subscription a saved conversation ran on from its model", () => {
    expect(madeBy("haiku")).toBe("claude");
    expect(madeBy("claude-haiku-4-5-20251001")).toBe("claude");
    expect(madeBy("gpt-6-luna")).toBe("chatgpt");
    expect(madeBy("")).toBeNull();
    expect(madeBy("llama")).toBeNull();
  });
});

describe("recent answers", () => {
  const land = findable({
    id: "c",
    at: 0,
    model: "",
    turns: [{ question: "How do I land a change?", answer: "" }],
  });

  it("match when every word typed starts a word of the question", () => {
    expect(matchesAnswer(land, "land change")).toBe(true);
    expect(matchesAnswer(land, "chan")).toBe(true);
    expect(matchesAnswer(land, "land merge")).toBe(false);
    expect(matchesAnswer(land, "  ")).toBe(false);
  });

  it("match on any question of a conversation, titled by the first", () => {
    const conversation = {
      id: "c",
      at: 0,
      model: "",
      turns: [
        { question: "How do I land a change?", answer: "" },
        { question: "And when the hook fails?", answer: "" },
      ],
    };
    expect(matchesAnswer(findable(conversation), "land hook")).toBe(true);
    expect(titleOf(conversation)).toBe("How do I land a change?");
  });

  it("say how long ago they were asked", () => {
    const now = 1_000_000;
    expect(ageLabel(now - 10, now)).toBe("Just now");
    expect(ageLabel(now - 5 * 60, now)).toBe("5 min ago");
    expect(ageLabel(now - 2 * 3600, now)).toBe("2 h ago");
    expect(ageLabel(now - 26 * 3600, now)).toBe("Yesterday");
  });
});
