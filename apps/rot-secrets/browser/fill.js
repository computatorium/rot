const api = globalThis.browser ?? globalThis.chrome;
const HOST = "org.rot.secrets";

function ask(message) {
  return api.runtime.sendNativeMessage(HOST, message);
}

function base64(bytes) {
  return btoa(String.fromCharCode(...bytes));
}

function bytesOf(text) {
  return Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
}

function random(length) {
  return crypto.getRandomValues(new Uint8Array(length));
}

async function identity() {
  const stored = await api.storage.local.get(["id", "key"]);
  if (stored.id && stored.key) {
    return stored;
  }
  const fresh = {
    id: [...random(16)].map((b) => b.toString(16).padStart(2, "0")).join(""),
    key: base64(random(32)),
  };
  await api.storage.local.set(fresh);
  return fresh;
}

async function fingerprint() {
  const { key } = await identity();
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytesOf(key)));
  const hex = [...digest.slice(0, 10)].map((b) => b.toString(16).padStart(2, "0")).join("");
  return hex.match(/.{4}/g).join(" ");
}

async function signed(payload) {
  const { id, key } = await identity();
  const body = JSON.stringify({ ...payload, at: Math.floor(Date.now() / 1000) });
  const nonce = base64(random(18));
  const hmac = await crypto.subtle.importKey("raw", bytesOf(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const mac = await crypto.subtle.sign("HMAC", hmac, new TextEncoder().encode(`${nonce}.${body}`));
  return ask({ type: "request", id, nonce, payload: body, mac: base64(new Uint8Array(mac)) });
}

async function request(payload) {
  const reply = await signed(payload);
  if (reply.type !== "unassociated") {
    return reply;
  }
  const { id, key } = await identity();
  const joined = await ask({ type: "associate", id, key });
  if (joined.type !== "associated") {
    return joined;
  }
  return signed(payload);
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
  const reply = await request({ type: "fill", origin, id });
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
