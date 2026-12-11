const api = globalThis.browser ?? globalThis.chrome;
const HOST = "org.rot.secrets";

function ask(message) {
  return api.runtime.sendNativeMessage(HOST, message);
}

function originOf(tab) {
  try {
    const url = new URL(tab.url);
    return url.protocol === "https:" || url.protocol === "http:" ? url.origin : null;
  } catch {
    return null;
  }
}

function fillPage(expected, username, password, totp) {
  if (location.origin !== expected) {
    return false;
  }
  const visible = (el) => !el.disabled && !el.readOnly && el.getClientRects().length > 0;
  const set = (el, value) => {
    el.focus();
    el.value = value;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const fields = [...document.querySelectorAll("input")].filter(visible);
  const secret = fields.find((el) => el.type === "password");
  const named = (el) => /user|login|email|account|name/i.test(`${el.name} ${el.id} ${el.autocomplete}`);
  const textual = (el) => ["text", "email", "tel", ""].includes(el.type);
  let user = null;
  if (secret) {
    const before = fields.slice(0, fields.indexOf(secret)).filter(textual);
    user = before.reverse().find(named) ?? before[0] ?? null;
  } else {
    user = fields.filter(textual).find(named) ?? null;
  }
  const code = fields.find((el) => el.autocomplete === "one-time-code" || /otp|totp|2fa|code/i.test(`${el.name} ${el.id}`));
  if (user && username) {
    set(user, username);
  }
  if (secret) {
    set(secret, password);
  } else if (code && totp) {
    set(code, totp);
  }
  return Boolean(user || secret || code);
}

async function fillTab(tab, id) {
  const origin = originOf(tab);
  if (!origin) {
    return { type: "error", error: "This page cannot be filled." };
  }
  const reply = await ask({ type: "fill", origin, id });
  if (reply.type !== "fill") {
    return reply;
  }
  const [result] = await api.scripting.executeScript({
    target: { tabId: tab.id },
    func: fillPage,
    args: [origin, reply.username, reply.password, reply.totp ?? null],
  });
  return result?.result ? { type: "filled" } : { type: "error", error: "No login form was found." };
}
