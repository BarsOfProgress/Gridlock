function soundPicker(add, settings, save, request) {
  document.body.classList.add("sound");
  const manual = add(document.querySelector("body > details"), "details");
  add(manual, "summary", "Enter IDs manually");
  function idField(title, key) {
    const row = add(manual, "label");
    add(row, "span", title);
    const field = add(row, "input");
    field.inputMode = "numeric";
    field.value = settings[key] || "";
    field.onchange = () => {
      save({ [key]: field.value.trim() });
      if (data) mark();
    };
    return field;
  }
  const serverField = idField("Server ID", "server");
  const soundField = idField("Sound ID", "sound");
  const bar = add(document.body, "div");
  bar.className = "bar";
  const search = add(bar, "input");
  search.type = "search";
  search.placeholder = "Search sounds or servers";
  search.setAttribute("aria-label", search.placeholder);
  const refresh = add(bar, "button", "↻");
  refresh.id = "refresh";
  refresh.title = "Refresh sounds";
  refresh.setAttribute("aria-label", refresh.title);
  const main = add(document.body, "main");
  const status = add(add(document.body, "footer"), "span");
  status.id = "status";
  status.setAttribute("role", "status");
  let data = null, connected = false;
  const closed = new Set();
  const make = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    return n;
  };
  function art(src, fallback) {
    const box = make("span", "art", fallback);
    if (src && /^https:\/\/cdn\.discordapp\.com\/(icons|emojis)\//.test(src)) {
      const img = make("img");
      img.alt = "";
      img.loading = "lazy";
      img.onerror = () => box.textContent = fallback;
      img.src = src;
      box.replaceChildren(img);
    }
    return box;
  }
  function mark() {
    for (const b of main.querySelectorAll("button")) {
      b.setAttribute("aria-pressed", String(b.dataset.id === String(settings.sound)));
    }
    status.textContent =
      data.sounds.find((s) => String(s.sound_id) === String(settings.sound))?.name ||
      data.sounds.length + " sounds";
    status.title = status.textContent;
  }
  function render() {
    if (!data) return;
    main.replaceChildren();
    const term = search.value.trim().toLowerCase();
    const groups = new Map(data.guilds.map((g) => [g.id, { ...g, items: [] }]));
    const byId = new Map();
    for (const s of data.sounds) {
      byId.set(String(s.sound_id), s);
      const id = s.guild_id;
      if (!groups.has(id)) {
        groups.set(id, {
          id,
          name: id ? "Server · " + String(id).slice(-4) : "Discord",
          items: [],
        });
      }
      groups.get(id).items.push(s);
    }
    function section(id, name, url, rows, symbol) {
      if (!rows.length) return;
      const details = make("details"), summary = make("summary"), grid = make("div", "grid");
      details.open = !!term || !closed.has(id);
      details.ontoggle = () => {
        if (!term && details.isConnected) details.open ? closed.delete(id) : closed.add(id);
      };
      summary.append(art(url, symbol || name.slice(0, 1)), document.createTextNode(name));
      for (const s of rows) {
        const b = make("button"),
          url = s.emoji_id
            ? "https://cdn.discordapp.com/emojis/" + s.emoji_id + ".png?size=64"
            : "";
        b.dataset.id = String(s.sound_id);
        b.title = s.name;
        b.setAttribute("aria-label", s.name);
        b.append(art(url, s.emoji_name || "♫"), make("span", "name", s.name));
        b.onclick = () => {
          soundField.value = String(s.sound_id);
          serverField.value = String(s.guild_id || "");
          save({ sound: soundField.value, server: serverField.value });
          mark();
        };
        grid.append(b);
      }
      details.append(summary, grid);
      main.append(details);
    }
    if (!term) {
      const freq = data.frequent.length;
      section(
        "top",
        freq ? "Frequently Used" : "On Your Deck",
        "",
        (freq ? data.frequent : data.assigned).map((id) => byId.get(id)).filter(Boolean),
        freq ? "◷" : "▦",
      );
    }
    for (const g of groups.values()) {
      const rows = g.items.filter((s) =>
        g.name.toLowerCase().includes(term) || s.name.toLowerCase().includes(term)
      );
      section(g.id, g.name, g.icon_url, rows);
    }
    if (!main.children.length) {
      main.append(
        make(
          "p",
          "",
          term ? "No matching sounds or servers." : "Discord returned no sounds. Try refreshing.",
        ),
      );
    }
    mark();
  }

  search.oninput = () => {
    render();
    main.scrollTop = 0;
  };
  function load() {
    if (!data) main.textContent = "Loading sounds…";
    request();
  }
  refresh.onclick = load;
  return (reply) => {
    if (reply.level) {
      if (reply.level === "connected" && !connected) load();
      connected = reply.level === "connected";
    }
    if (reply.list !== "sound") return;
    if (reply.error) {
      status.textContent = reply.error;
      if (!data) main.textContent = "Sounds unavailable. Check Discord and refresh.";
      return;
    }
    data = reply;
    render();
  };
}
