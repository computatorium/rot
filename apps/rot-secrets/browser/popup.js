const status = document.getElementById("status");
const list = document.getElementById("logins");
const unlock = document.getElementById("unlock");
const key = document.getElementById("key");

function say(text) {
  status.textContent = text;
}

async function show() {
  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  const origin = tab && originOf(tab);
  if (!origin) {
    say("This page cannot be filled.");
    return;
  }
  let reply;
  try {
    reply = await request({ type: "logins", origin });
  } catch {
    say("Rot Secrets is not installed for this browser.");
    return;
  }
  if (reply.type === "locked") {
    say("Secrets is locked.");
    unlock.hidden = false;
    return;
  }
  if (reply.type === "error") {
    say(reply.error);
    return;
  }
  if (reply.logins.length === 0) {
    say(`No saved login for ${new URL(origin).host}.`);
    return;
  }
  say(new URL(origin).host);
  for (const login of reply.logins) {
    const item = document.createElement("li");
    const button = document.createElement("button");
    const title = document.createElement("span");
    const user = document.createElement("small");
    title.textContent = login.title;
    user.textContent = login.username;
    button.append(title, user);
    button.addEventListener("click", async () => {
      const done = await fillTab(tab, login.id);
      if (done.type === "filled") {
        window.close();
      } else {
        say(done.error ?? "Secrets is locked.");
      }
    });
    item.append(button);
    list.append(item);
  }
}

unlock.addEventListener("click", async () => {
  await ask({ type: "unlock" });
  window.close();
});

fingerprint().then((text) => {
  key.textContent = `This browser's key: ${text}`;
});

show();
