// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import ExtensionsPanel from "../extensions/ExtensionsPanel";
import SkillsTab from "../extensions/SkillsTab";
import RemoteServers from "../extensions/RemoteServers";
import McpPanel from "../settings/McpPanel";
import { setUiLanguage } from "../i18n";
import { BACKEND_ERRORS } from "../backendErrors";
import { translations } from "../translations";
import { ES } from "../extensions/descriptions.es";
import { FR } from "../extensions/descriptions.fr";
import { RU } from "../extensions/descriptions.ru";
import servers from "../../../core/crates/mcp/data/catalogue.json";
import type { McpCatalogueEntry } from "../types";

const catalogue = servers as unknown as McpCatalogueEntry[];

/** The extensions screen: a remote server is labelled before it is switched on, and switches are
 * global, the same for Chat and every project. */

const t = (key: string) => translations.en[key] || key;

function stubBridge(overrides: Record<string, unknown> = {}) {
  const calls: { method: string; args: unknown[] }[] = [];

  const record =
    (method: string, answer: unknown) =>
    async (...args: unknown[]) => {
      calls.push({ method, args });
      return answer;
    };

  vi.stubGlobal("window", {
    draggy: {
      mcp: {
        catalogue: record("catalogue", { servers: [] }),
        config: record("config", { config: {} }),
        running: record("running", { servers: [] }),
        enabled: record("enabled", { success: true, ids: [] }),
        setEnabled: record("setEnabled", { success: true, ids: [] }),
        save: record("save", { success: true }),
        forget: record("forget", { success: true }),
        signIn: record("signIn", { success: true }),
        signOut: record("signOut", { success: true }),
        search: record("search", { success: true, entries: [] }),
        start: record("start", {}),
        reach: record("reach", { success: true }),
        stop: record("stop", {}),
        ...overrides,
      },
      skills: {
        list: record("skills.list", { success: true, skills: [] }),
        openFolder: record("skills.openFolder", ""),
      },
    },
  });

  return calls;
}

afterEach(() => {
  cleanup();
  setUiLanguage("en");
  vi.unstubAllGlobals();
});

describe("the three lists", () => {
  it("opens on the servers Draggy ships", async () => {
    stubBridge();
    render(<ExtensionsPanel t={t} />);

    expect(screen.getByRole("tab", { name: "Servers" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Remote" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Skills" })).toBeTruthy();
  });

  it("switches to the skills it knows about", async () => {
    stubBridge();
    render(<ExtensionsPanel t={t} />);

    await act(async () => screen.getByRole("tab", { name: "Skills" }).click());

    expect(screen.getByText("No skills yet")).toBeTruthy();
  });
});

describe("the skills list", () => {
  const SHELF = [
    {
      id: "invoices",
      name: "Invoices",
      description: "How we invoice.",
      path: "C:\\skills\\invoices",
      source: "user",
      surface: "both",
      enabled: true,
    },
    {
      id: "release",
      name: "Release",
      description: "How we release.",
      path: "C:\\project\\.draggy\\skills\\release",
      source: "project",
      surface: "both",
      enabled: true,
    },
    {
      id: "proofreader",
      name: "proofreader",
      description: "Corrects spelling and grammar.",
      path: "C:\\draggy\\skills-library\\proofreader",
      source: "library",
      category: "writing-editing",
      surface: "chat",
      enabled: true,
    },
    {
      id: "dockerfile",
      name: "dockerfile",
      description: "Containerises applications.",
      path: "C:\\draggy\\skills-library\\dockerfile",
      source: "library",
      category: "software-planning",
      surface: "code",
      enabled: false,
    },
  ];

  function stubSkills() {
    const setEnabled = vi.fn(async () => ({ success: true }));
    const read = vi.fn(async (_workspace: string, id: string) => ({
      success: true,
      skill: { ...SHELF.find((one) => one.id === id), body: `Steps for ${id}.`, files: ["checklist.md"] },
    }));

    vi.stubGlobal("window", {
      draggy: {
        skills: {
          list: async () => ({ success: true, skills: SHELF }),
          read,
          setEnabled,
          openFolder: async () => "",
        },
      },
    });

    return { setEnabled, read };
  }

  async function show() {
    await act(async () => {
      render(<SkillsTab workspaceId="w1" t={t} />);
    });
  }

  it("lists every skill in one A to Z list and tags the project's and the user's", async () => {
    stubSkills();
    await show();

    const names = screen.getAllByRole("switch").map((toggle) => toggle.getAttribute("aria-label"));

    expect(names).toEqual([...names].sort((one, other) => one!.localeCompare(other!)));
    expect(screen.queryAllByRole("heading")).toHaveLength(0);
    expect(screen.getByText("This project")).toBeTruthy();
    expect(screen.getByText("Your skills")).toBeTruthy();
    expect(screen.getByText("3 of 4 switched on")).toBeTruthy();
  });

  it("switches back and says so when a switch could not be saved", async () => {
    const { setEnabled } = stubSkills();
    setEnabled.mockResolvedValueOnce({ success: false, error: "Draggy could not save the skill switch." } as never);
    await show();
    const [first] = screen.getAllByRole("switch");
    const before = first.getAttribute("aria-checked");

    await act(async () => first.click());

    expect(first.getAttribute("aria-checked")).toBe(before);
    expect(screen.getByRole("alert").textContent).toBe(t("backendSkillNotSaved"));
  });

  it("says that the switches cannot be read, and shows them once they are", async () => {
    stubSkills();
    const list = vi.fn(async () => ({ success: true, skills: SHELF }));
    list.mockResolvedValueOnce({ success: true, skills: SHELF, problem: "Draggy could not read which skills are on, so they stay off for now. Try again." } as never);
    Object.assign(window.draggy!.skills, { list });
    await show();
    expect(screen.getByRole("alert").textContent).toBe(t("backendSkillsUnread"));
    expect(screen.queryAllByRole("switch")).toHaveLength(0);

    await act(async () => screen.getByRole("button", { name: t("retry") }).click());

    expect(screen.getAllByRole("switch")).toHaveLength(SHELF.length);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("does not show mode tag badges on skills", async () => {
    stubSkills();
    await show();

    expect(screen.queryByText("Chat")).toBeNull();
    expect(screen.queryByText("Code", { selector: "span" })).toBeNull();
  });

  it("switches a skill for the whole app when its switch is flipped", async () => {
    const { setEnabled } = stubSkills();
    await show();

    const toggle = screen.getByRole("switch", { name: "dockerfile" });
    expect(toggle.getAttribute("aria-checked")).toBe("false");

    await act(async () => fireEvent.click(toggle));

    expect(setEnabled).toHaveBeenCalledWith("dockerfile", true);
    expect(screen.getByRole("switch", { name: "dockerfile" }).getAttribute("aria-checked")).toBe("true");
  });

  it("finds a skill by what it does, and by whether it is on", async () => {
    stubSkills();
    await show();

    fireEvent.change(screen.getByRole("textbox", { name: "Search skills" }), { target: { value: "grammar" } });
    expect(screen.getByText("proofreader")).toBeTruthy();
    expect(screen.queryByText("Invoices")).toBeNull();

    fireEvent.change(screen.getByRole("textbox", { name: "Search skills" }), { target: { value: "" } });
    fireEvent.click(screen.getByRole("radio", { name: "Off" }));
    expect(screen.getByText("dockerfile")).toBeTruthy();
    expect(screen.queryByText("proofreader")).toBeNull();
  });

  it("shows a skill's instructions and files without switching it on", async () => {
    const { read, setEnabled } = stubSkills();
    await show();

    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "Instructions: dockerfile" })),
    );

    expect(read).toHaveBeenCalledWith("w1", "dockerfile");
    expect(screen.getByText("Steps for dockerfile.")).toBeTruthy();
    expect(screen.getByText("checklist.md")).toBeTruthy();
    expect(setEnabled).not.toHaveBeenCalled();
  });

  /** One of the user's own skills, opened with the pencil. */
  async function openForEditing(answer: unknown, saved: unknown = { success: true, id: "invoices" }) {
    stubSkills();
    const bridge = window.draggy!.skills;
    const save = vi.fn(async () => saved);
    Object.assign(bridge, { forEditing: vi.fn(async () => answer), save });
    await show();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Edit skill: Invoices" })));
    return { bridge, save };
  }

  const text = "---\nname: Our Invoices\ndescription: Ours.\nlicense: MIT\n---\n\n" + "x".repeat(30_000);
  const whole = { success: true, skill: { description: "Ours.", body: "x".repeat(30_000), text } };

  it("edits the whole skill and hands back the file it opened", async () => {
    const { bridge, save } = await openForEditing(whole);
    expect(bridge.forEditing).toHaveBeenCalledWith("invoices");

    fireEvent.change(screen.getByLabelText("Description"), { target: { value: "Our invoices." } });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));

    expect(save).toHaveBeenCalledWith({
      name: "invoices",
      description: "Our invoices.",
      body: "x".repeat(30_000),
      opened: text,
    });
  });

  it("keeps the typed text on screen when the file changed meanwhile", async () => {
    const error = Object.keys(BACKEND_ERRORS).find((sentence) => BACKEND_ERRORS[sentence] === "backendSkillChanged");
    await openForEditing(whole, { success: false, error });
    fireEvent.change(screen.getByLabelText("Description"), { target: { value: "Our invoices." } });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));

    expect(screen.getByRole("alert").textContent).toBe(t("backendSkillChanged"));
    expect(screen.getByDisplayValue("Our invoices.")).toBeTruthy();
  });

  it("says why a skill cannot be opened", async () => {
    await openForEditing({ success: false, error: "That skill could not be read." });
    expect(screen.getByRole("alert").textContent).toBe(t("backendSkillUnreadable"));
    expect(screen.queryByTestId("skill-editor")).toBeNull();
  });

  it("notes that skills past 40 are passed by name only, and only when more than 40 are switched on", async () => {
    const makeSkills = (count: number) =>
      Array.from({ length: count }, (_, index) => {
        const id = `skill-${String(index).padStart(2, "0")}`;
        return {
          id,
          name: id,
          description: "Does something.",
          path: `C:\\skills\\${id}`,
          source: "user" as const,
          enabled: true,
        };
      });

    const stubMany = (count: number) => {
      vi.stubGlobal("window", {
        draggy: {
          skills: {
            list: async () => ({ success: true, skills: makeSkills(count) }),
            read: async () => ({ success: false }),
            setEnabled: vi.fn(async () => ({ success: true })),
            openFolder: async () => "",
          },
        },
      });
    };

    const note = () => screen.queryByText(t("skillsOverCap").replace("{cap}", "40"));

    stubMany(40);
    await show();
    expect(note()).toBeNull();

    cleanup();
    stubMany(41);
    await show();
    expect(note()).toBeTruthy();

    await act(async () => fireEvent.click(screen.getByRole("switch", { name: "skill-00" })));
    expect(note()).toBeNull();

    await act(async () => fireEvent.click(screen.getByRole("switch", { name: "skill-00" })));
    fireEvent.change(screen.getByRole("textbox", { name: "Search skills" }), { target: { value: "skill-00" } });
    expect(note()).toBeTruthy();
  });
});

describe("a server somewhere else", () => {
  const config = {
    tickets: {
      enabled: false,
      env: {},
      arguments: {},
      url: "https://tickets.example/mcp",
      name: "Tickets",
    },
  };

  it("lists a saved remote server by its address", () => {
    stubBridge();
    render(
      <RemoteServers
        config={config}
        enabled={[]}
        t={t}
        onChanged={() => {}}
      />,
    );

    expect(screen.getByText("https://tickets.example/mcp")).toBeTruthy();
  });

  it("switches on for the whole app, not for one workspace", async () => {
    const calls = stubBridge();
    render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);

    await act(async () => screen.getByRole("switch", { name: "Tickets" }).click());

    expect(calls).toContainEqual({ method: "setEnabled", args: ["tickets", true] });
  });

  describe("that is switched on", () => {
    const state = (status: string, error: string | null = null) => ({ id: "tickets", status, error, tools: [{ name: "find" }, { name: "close" }] });
    const row = () => screen.getByText("https://tickets.example/mcp").closest("p")!.textContent;
    const REFUSED = "Nothing answers at that address.";

    it("says whether it was reached, why not, and asks again on a click", async () => {
      const answers = [state("error", REFUSED), state("ready")];
      const reach = vi.fn(async () => ({ success: true, state: answers.shift() }));
      stubBridge({ reach });
      render(<RemoteServers config={config} enabled={["tickets"]} t={t} onChanged={() => {}} />);
      // The page is there before the server answers.
      expect(row()).toContain("Connecting…");

      expect(await screen.findByText(t("backendMcpRefused"))).toBeTruthy();
      expect(row()).toContain("Not connected");
      expect(screen.getByRole("switch", { name: "Tickets" }).getAttribute("aria-checked")).toBe("true");

      await act(async () => screen.getByRole("button", { name: "Retry" }).click());
      expect(row()).toContain("Connected · 2 tools");
      expect(screen.queryByText(t("backendMcpRefused"))).toBeNull();
      expect(reach).toHaveBeenCalledTimes(2);
    });

    it("offers the sign-in when the server asks for it", async () => {
      const signIn = vi.fn(async () => ({ success: true, state: state("ready") }));
      stubBridge({ signIn, reach: async () => ({ success: true, state: state("error", "That server wants you to sign in first.") }) });
      render(<RemoteServers config={config} enabled={["tickets"]} t={t} onChanged={() => {}} />);

      fireEvent.click(await screen.findByRole("button", { name: "Sign in" }));
      await vi.waitFor(() => expect(row()).toContain("Connected · 2 tools"));
      expect(signIn).toHaveBeenCalledWith("tickets");
    });

    it("counts a single tool as one", async () => {
      const one = { ...state("ready"), tools: [{ name: "find" }] };
      stubBridge({ reach: async () => ({ success: true, state: one }) });
      render(<RemoteServers config={config} enabled={["tickets"]} t={t} onChanged={() => {}} />);
      await vi.waitFor(() => expect(row()).toContain("Connected · 1 tool"));
      expect(row()).not.toContain("1 tools");
    });

    it("does not show the last answer of a deleted server under a new one of the same name", async () => {
      stubBridge({
        reach: async () => ({ success: true, state: state("error", REFUSED) }),
        setEnabled: () => new Promise<object>(() => {}),
        forget: async () => ({ success: true }),
      });
      const list = (enabled: string[], saved = config) => <RemoteServers config={saved} enabled={enabled} t={t} onChanged={() => {}} />;
      const { rerender } = render(list(["tickets"]));
      expect(await screen.findByText(t("backendMcpRefused"))).toBeTruthy();
      await act(async () => screen.getByRole("button", { name: /Actions for .*Tickets/ }).click());
      await act(async () => screen.getByRole("menuitem", { name: "Delete" }).click());
      await act(async () => within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }).click());

      rerender(list([], {} as typeof config));
      rerender(list([]));
      await act(async () => screen.getByRole("switch", { name: "Tickets" }).click());
      expect(row()).toContain("Connecting…");
      expect(screen.queryByText(t("backendMcpRefused"))).toBeNull();
    });

    it("moves the switch at once, and it can go back while the server has not answered", async () => {
      let answer = (_: object) => {};
      const setEnabled = vi.fn((_: string, on: boolean) => (on ? new Promise<object>((resolve) => (answer = resolve)) : Promise.resolve({ success: true, ids: [] })));
      stubBridge({ setEnabled });
      render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);
      const toggle = screen.getByRole("switch", { name: "Tickets" });

      await act(async () => toggle.click());
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      expect(row()).toContain("Connecting…");
      await act(async () => toggle.click());
      await act(async () => answer({ success: true, state: state("error", "The tickets server was stopped.") }));
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      expect(row()).toContain("Off");
      expect(screen.queryByText("The tickets server was stopped.")).toBeNull();
    });
  });

  it("asks nothing of a server that is off", async () => {
    const calls = stubBridge();
    render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);
    await act(async () => {});
    expect(calls).toEqual([]);
    expect(screen.getByText("Off")).toBeTruthy();
  });

  it("signs in through the server it was given", async () => {
    const calls = stubBridge();
    render(
      <RemoteServers
        config={config}
        enabled={[]}
        t={t}
        onChanged={() => {}}
      />,
    );

    await act(async () => screen.getByRole("button", { name: /Actions for .*Tickets/ }).click());
    await act(async () => screen.getByRole("menuitem", { name: "Sign in" }).click());

    expect(calls).toContainEqual({ method: "signIn", args: ["tickets"] });
  });

  it("says so when the sign-in fails, with the server's reason", async () => {
    stubBridge({ signIn: async () => ({ success: false, error: "The sign-in timed out." }) });
    render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);

    await act(async () => screen.getByRole("button", { name: /Actions for .*Tickets/ }).click());
    await act(async () => screen.getByRole("menuitem", { name: "Sign in" }).click());

    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Tickets");
    expect(alert.textContent).toContain("The sign-in timed out.");
  });

  it("saves a new one with the address the user typed", async () => {
    const calls = stubBridge();
    render(
      <RemoteServers
        config={{}}
        enabled={[]}
        t={t}
        onChanged={() => {}}
      />,
    );

    expect(screen.getByText("No remote servers yet")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add a remote server" }));

    const dialog = screen.getByRole("dialog", { name: "Add a remote server" });
    fireEvent.change(within(dialog).getByRole("textbox", { name: "Name" }), { target: { value: "Our tools" } });
    fireEvent.change(within(dialog).getByRole("textbox", { name: "Address" }), {
      target: { value: "https://tools.example/mcp" },
    });

    await act(async () => within(dialog).getByRole("button", { name: "Add" }).click());

    const saved = calls.find((call) => call.method === "save");
    expect(saved?.args[0]).toBe("our-tools");
    expect(saved?.args[1]).toMatchObject({
      url: "https://tools.example/mcp",
      name: "Our tools",
      // Never on by default: a remote server waits to be asked.
      enabled: false,
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("a server row", () => {
  const github = {
    id: "github",
    name: "GitHub",
    description: "GitHub issues and PRs",
    package: "@modelcontextprotocol/server-github",
    docs: "https://www.npmjs.com/package/@modelcontextprotocol/server-github",
    args: [],
    env: [],
  };

  it("says a running server is running and how many tools it brings", async () => {
    stubBridge({
      catalogue: async () => ({ success: true, servers: [github] }),
      config: async () => ({ config: { github: { enabled: true, env: {}, arguments: {} } } }),
      running: async () => ({
        success: true,
        servers: [{ id: "github", status: "ready", error: null, tools: [{ name: "a" }, { name: "b" }] }],
      }),
    });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    expect(screen.getByText("Running · 2 tools")).toBeTruthy();
    expect(screen.getByText("@modelcontextprotocol/server-github")).toBeTruthy();
    expect(screen.getByRole("switch", { name: "GitHub" }).getAttribute("aria-checked")).toBe("true");
  });

  it("says a server that is switched off is off", async () => {
    stubBridge({ catalogue: async () => ({ success: true, servers: [github] }) });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    expect(screen.getByText("Off", { selector: "span.tabular-nums" })).toBeTruthy();
  });

  it("lets a server that is no longer offered be deleted", async () => {
    const calls = stubBridge({
      catalogue: async () => ({ success: true, servers: [{ ...github, retired: true }] }),
    });

    await act(async () => {
      render(<McpPanel t={t} />);
    });
    expect(screen.getByText(/^No longer offered\./)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Actions for GitHub" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
    await act(async () => {
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    });
    expect(calls.find((call) => call.method === "forget")?.args).toEqual(["github", false]);
  });

  it("offers no deletion for a server that is still in the list", async () => {
    stubBridge({ catalogue: async () => ({ success: true, servers: [github] }) });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    fireEvent.click(screen.getByRole("button", { name: "Actions for GitHub" }));
    expect(await screen.findByRole("menuitem", { name: "Package docs" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Delete" })).toBeNull();
  });
});

describe("the text under a field", () => {
  const hinted = catalogue.flatMap((entry) =>
    entry.env.filter((field) => field.hint).map((field) => ({ entry, field, key: `mcp:${entry.id}.${field.key}` })),
  );

  it("exists in every language", () => {
    expect(hinted.length).toBeGreaterThan(0);
    for (const { key } of hinted) {
      for (const table of [ES, FR, RU]) expect(table[key], key).toBeTruthy();
    }
  });

  it.each(["en", "fr", "es", "ru"])("is shown in the user's language: %s", async (language) => {
    const { entry, field, key } = hinted[0];
    const words = (name: string) => translations[language][name] || name;
    stubBridge({ catalogue: async () => ({ success: true, servers: [{ ...entry, docs: "" }] }) });
    await act(async () => {
      render(<McpPanel t={words} />);
    });
    fireEvent.click(screen.getByRole("switch", { name: entry.name }));

    const hint = { en: field.hint, fr: FR[key], es: ES[key], ru: RU[key] }[language];
    const input = screen.getByLabelText(field.label);
    expect(document.getElementById(input.getAttribute("aria-describedby") ?? "")?.textContent).toBe(hint);
  });
});

describe("adding an npm server from the registry", () => {
  const registryEntry = {
    id: "weather",
    name: "Weather",
    description: "Weather info for anywhere.",
    source: "registry" as const,
    docs: "https://github.com/someone/weather",
    package: "@someone/weather-mcp",
    args: [],
    env: [],
  };

  it("saves an npm registry result with its package name and metadata", async () => {
    const calls = stubBridge({
      search: async () => ({ success: true, entries: [registryEntry] }),
    });

    render(<McpPanel t={t} />);

    const searchInput = screen.getByPlaceholderText("Search extensions");
    fireEvent.change(searchInput, { target: { value: "weather" } });

    await act(async () => screen.getByRole("button", { name: "Search the registry" }).click());

    expect(screen.getByText("Weather")).toBeTruthy();
    expect(screen.getByText("Weather info for anywhere.")).toBeTruthy();

    await act(async () => screen.getByRole("button", { name: "Add" }).click());

    const saved = calls.find((call) => call.method === "save");
    expect(saved?.args[0]).toBe("weather");
    expect(saved?.args[1]).toMatchObject({
      enabled: false,
      package: "@someone/weather-mcp",
      name: "Weather",
    });
  });

  const add = async (entry: object, config: object) => {
    const calls = stubBridge({
      config: async () => ({ success: true, config }),
      search: async () => ({ success: true, entries: [entry] }),
    });
    render(<McpPanel t={t} />);
    await act(async () => {});
    fireEvent.change(screen.getByPlaceholderText("Search extensions"), { target: { value: "weather" } });
    await act(async () => screen.getByRole("button", { name: "Search the registry" }).click());
    await act(async () => screen.getByRole("button", { name: "Add" }).click());
    return calls.find((call) => call.method === "save")?.args;
  };
  const KEY = { key: "WEATHER_KEY", label: "Key", required: true, secret: true };

  it("saves which key a registry server needs, so that its row has a field for it", async () => {
    const [id, saved] = (await add({ ...registryEntry, env: [KEY] }, {})) ?? [];
    expect(id).toBe("weather");
    expect(saved).toMatchObject({ args: [], envDeclarations: [KEY] });
  });

  it("teaches a server that is there already its fields, and leaves the rest of it alone", async () => {
    const mine = {
      enabled: true, name: "My weather", package: registryEntry.package, env: { WEATHER_KEY: "secret" }, arguments: {},
      envDeclarations: [{ key: "MODE", label: "Mode" }],
    };
    const [id, saved] = (await add({ ...registryEntry, id: "com-someone-weather", env: [KEY] }, { "my-weather": mine })) ?? [];
    expect(id).toBe("my-weather");
    expect(saved).toMatchObject({ enabled: true, name: "My weather", env: mine.env, envDeclarations: [KEY, { key: "MODE", label: "Mode" }] });
    // It has lost its arguments, and an empty list would say that there never were any.
    expect((saved as { args?: string[] }).args).toBeUndefined();
  });

  it("surfaces a save failure instead of ignoring it", async () => {
    stubBridge({
      search: async () => ({ success: true, entries: [registryEntry] }),
      save: async () => ({ success: false, error: 'There is no server called "weather".' }),
    });

    render(<McpPanel t={t} />);

    fireEvent.change(screen.getByPlaceholderText("Search extensions"), { target: { value: "weather" } });
    await act(async () => screen.getByRole("button", { name: "Search the registry" }).click());
    await act(async () => screen.getByRole("button", { name: "Add" }).click());

    expect(screen.getByText('There is no server called "weather".')).toBeTruthy();
  });

  it("shows a delete button for registry servers and calls forget", async () => {
    const calls = stubBridge({
      catalogue: async () => ({
        success: true,
        servers: [
          {
            id: "weather",
            name: "Weather",
            description: "Weather info",
            package: "@someone/weather-mcp",
            docs: "https://github.com/someone/weather",
            source: "registry",
            args: [],
            env: [],
          },
        ],
      }),
    });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    expect(screen.getByText("Weather")).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: /Actions for .*Weather/ })));
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Delete" })));

    expect(calls).not.toContainEqual({ method: "forget", args: ["weather", false] });
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/Delete.*Weather.*\?/)).toBeTruthy();
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Delete" })));

    expect(calls).toContainEqual({ method: "forget", args: ["weather", false] });
  });

  it("does not offer a toggle to enable or disable interfaces", async () => {
    stubBridge({
      catalogue: async () => ({
        success: true,
        servers: [
          {
            id: "github",
            name: "GitHub",
            description: "GitHub issues and PRs",
            package: "@modelcontextprotocol/server-github",
            docs: "https://www.npmjs.com/package/@modelcontextprotocol/server-github",
            args: [],
            env: [{ key: "GITHUB_PERSONAL_ACCESS_TOKEN", label: "Token", secret: true, required: true }],
          },
        ],
      }),
    });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    await act(async () => fireEvent.click(screen.getByRole("button", { name: /Actions for .*GitHub/ })));
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Configure" })));

    expect(screen.queryByText("Interfaces")).toBeNull();
    expect(screen.queryByText("Let this server answer with a small interface instead of text.")).toBeNull();
  });

  it("says in the user's language what a server is missing", async () => {
    const env = [{ key: "KEY", label: "API key", secret: true, required: true }];
    const server = (id: string) => ({ id, name: id, description: "", package: id, args: [], env });
    stubBridge({
      catalogue: async () => ({ success: true, servers: [server("failed"), server("waiting")] }),
      config: async () => ({ config: { waiting: { enabled: true, env: {}, arguments: {} } } }),
      running: async () => ({ success: true, servers: [{ id: "failed", status: "error", error: "Not configured yet: API key.", tools: [] }] }),
    });
    setUiLanguage("fr");
    await act(async () => {
      render(<McpPanel t={(key) => translations.fr[key]} />);
    });
    expect(screen.getAllByText("Pas encore configuré : API key.")).toHaveLength(2);
  });

  it("hides stale not configured error once the required secret is typed in", async () => {
    stubBridge({
      catalogue: async () => ({
        success: true,
        servers: [
          {
            id: "composio",
            name: "Composio",
            description: "Connect to apps",
            package: "composio-mcp",
            docs: "https://composio.dev",
            args: [],
            env: [{ key: "COMPOSIO_API_KEY", label: "Composio API key", secret: true, required: true }],
          },
        ],
      }),
      running: async () => ({
        success: true,
        servers: [{ id: "composio", status: "error", error: "Not configured yet: Composio API key.", tools: [] }],
      }),
    });

    await act(async () => {
      render(<McpPanel t={t} />);
    });

    expect(screen.getByText("Not configured yet: Composio API key.")).toBeTruthy();

    await act(async () => fireEvent.click(screen.getByRole("button", { name: /Actions for .*Composio/ })));
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Configure" })));

    // Fill in the secret input.
    const inputs = screen.getAllByDisplayValue("");
    const secretInput = inputs.find((el) => (el as HTMLInputElement).type === "password");
    expect(secretInput).toBeTruthy();
    await act(async () => {
      fireEvent.change(secretInput!, { target: { value: "comp_secret_key" } });
    });

    expect(screen.queryByText("Not configured yet: Composio API key.")).toBeNull();
  });
});

