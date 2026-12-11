if (typeof importScripts === "function") {
  importScripts("fill.js");
}

api.commands.onCommand.addListener(async (command, tab) => {
  if (command !== "fill-first") {
    return;
  }
  const active = tab ?? (await api.tabs.query({ active: true, currentWindow: true }))[0];
  const origin = active && originOf(active);
  if (!origin) {
    return;
  }
  const reply = await request({ type: "logins", origin });
  if (reply.type === "locked") {
    await ask({ type: "unlock" });
    return;
  }
  const first = reply.logins?.[0];
  if (first) {
    await fillTab(active, first.id);
  }
});
