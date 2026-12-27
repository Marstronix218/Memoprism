const MAX_BYTES = 1024 * 1024;
const MAX_TEXT = 200_000;
const MAX_HEADERS = 64 * 1024;
const MAX_PARTS = 100;
const MAX_DEPTH = 12;

type Headers = Map<string, string>;
type Body = { text: string; html: boolean };

function rawBytes(value: string): Uint8Array {
  return Uint8Array.from(value, (character) => character.charCodeAt(0));
}

function decode(value: string, charset = "utf-8") {
  try {
    return new TextDecoder(charset, { fatal: true }).decode(rawBytes(value));
  } catch {
    throw new Error(`Couldn't read the email's ${charset} text. Export it as UTF-8 or paste the message text.`);
  }
}

function base64(value: string) {
  const compact = value.replace(/[\t\r\n ]/g, "");
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(compact)) throw new Error("The email contains invalid base64 data. Export the message again.");
  try { return atob(compact); }
  catch { throw new Error("The email contains invalid base64 data. Export the message again."); }
}

function quotedPrintable(value: string) {
  const joined = value.replace(/=\r?\n/g, "");
  if (/=(?![\da-f]{2})/i.test(joined)) throw new Error("The email contains invalid quoted-printable text. Export the message again.");
  return joined.replace(/=([\da-f]{2})/gi, (_, hex: string) => String.fromCharCode(parseInt(hex, 16)));
}

function headerText(value: string) {
  // Whitespace separating adjacent encoded words is folding, not part of the name.
  return value.replace(/(\?=)[\t ]+(?==\?)/g, "$1")
    .split(/(=\?[^?\s]+\?[bq]\?[^?]*\?=)/i)
    .map((part) => {
      const word = /^=\?([^?\s]+)\?([bq])\?([^?]*)\?=$/i.exec(part);
      return word ? decode(word[2].toLowerCase() === "b" ? base64(word[3]) : quotedPrintable(word[3].replace(/_/g, " ")), word[1]) : decode(part);
    }).join("").replace(/[\u0000-\u001f\u007f]/g, " ").trim();
}

function splitMessage(raw: string): { headers: Headers; body: string } {
  if (raw.startsWith("\n")) return { headers: new Map(), body: raw.slice(1) };
  const separator = raw.indexOf("\n\n");
  if (separator < 0 || separator > MAX_HEADERS) throw new Error("This file has no readable email headers. Choose an .eml message or paste its text.");
  const headers: Headers = new Map();
  const unfolded = raw.slice(0, separator).replace(/\n[\t ]+/g, " ");
  for (const line of unfolded.split("\n")) {
    const field = /^([!#$%&'*+.^_`|~\w-]+):[\t ]*(.*)$/.exec(line);
    if (!field) throw new Error("The email headers are incomplete. Export the message again.");
    const name = field[1].toLowerCase();
    if (!headers.has(name)) headers.set(name, field[2]);
  }
  return { headers, body: raw.slice(separator + 2) };
}

function parameter(value: string, name: string) {
  const match = new RegExp(`(?:^|;)\\s*${name}\\s*=\\s*(?:"((?:[^"\\\\]|\\\\.)*)"|([^;\\s]+))`, "i").exec(value);
  return match ? (match[1] ?? match[2]).replace(/\\(.)/g, "$1") : undefined;
}

function mimeBody(headers: Headers, body: string, budget: { parts: number }, depth = 0): Body {
  if (++budget.parts > MAX_PARTS || depth > MAX_DEPTH) throw new Error("This email has too many nested parts. Paste the message text instead.");
  const type = headers.get("content-type") ?? "text/plain";
  const media = type.split(";", 1)[0].trim().toLowerCase();
  const disposition = headers.get("content-disposition") ?? "";
  if (/^attachment(?:;|$)/i.test(disposition.trim()) || /(?:^|;)\s*filename\*?\s*=/i.test(disposition) || /(?:^|;)\s*name\*?\s*=/i.test(type)) return { text: "", html: false };
  if (media.startsWith("multipart/")) {
    const boundary = parameter(type, "boundary");
    if (!boundary || boundary.length > 200 || /[\r\n]/.test(boundary)) throw new Error("The email's multipart boundary is missing or invalid. Export it again.");
    const escaped = boundary.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const delimiter = new RegExp(`^--${escaped}(--)?[\\t ]*(?:\\n|$)`, "gm");
    const bodies: Body[] = [];
    let start: number | undefined;
    let closed = false;
    for (const match of body.matchAll(delimiter)) {
      if (start !== undefined) {
        const part = splitMessage(body.slice(start, match.index));
        bodies.push(mimeBody(part.headers, part.body.replace(/\n$/, ""), budget, depth + 1));
      }
      if (match[1]) { closed = true; break; }
      start = match.index + match[0].length;
    }
    if (!closed || !bodies.length) throw new Error("The email's multipart body is incomplete. Export it again.");
    const plain = bodies.filter((part) => part.text.trim());
    return { text: (media === "multipart/alternative" ? plain.slice(0, 1) : plain).map((part) => part.text).join("\n\n"), html: bodies.some((part) => part.html) };
  }
  if (media === "text/html") return { text: "", html: true };
  if (media !== "text/plain") return { text: "", html: false };
  const encoding = (headers.get("content-transfer-encoding") ?? "7bit").trim().toLowerCase();
  let decoded: string;
  if (encoding === "base64") decoded = base64(body);
  else if (encoding === "quoted-printable") decoded = quotedPrintable(body);
  else if (["7bit", "8bit", "binary"].includes(encoding)) decoded = body;
  else throw new Error(`The email uses an unsupported encoding (${encoding}). Paste the message text instead.`);
  return { text: decode(decoded, parameter(type, "charset")), html: false };
}

/** Read a user-selected .eml locally. The returned strings are plain text. Attachments are skipped. */
export function parseMail(bytes: Uint8Array): { title: string; text: string } {
  if (!bytes.length) throw new Error("This email file is empty.");
  if (bytes.length > MAX_BYTES) throw new Error("Choose an email of up to 1 MB, or paste its message text without attachments.");
  let raw = "";
  for (let offset = 0; offset < bytes.length; offset += 8192) raw += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
  const { headers, body } = splitMessage(raw.replace(/^\xef\xbb\xbf/, "").replace(/\r\n/g, "\n"));
  if (!["from", "to", "subject", "date", "mime-version", "content-type"].some((name) => headers.has(name))) throw new Error("This file doesn't contain an email message. Choose an .eml file or paste the message text.");
  const result = mimeBody(headers, body, { parts: 0 });
  const message = result.text.replace(/\r\n/g, "\n").replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "").trim();
  if (!message) throw new Error(result.html ? "This email only has an HTML body. Copy the visible message text and paste it into Source text." : "This email has no readable message text. Attachments aren't imported. Paste the message text instead.");
  const subject = headerText(headers.get("subject") ?? "");
  const metadata = ["from", "to", "date"].filter((name) => headers.has(name)).map((name) => `${name[0].toUpperCase()}${name.slice(1)}: ${headerText(headers.get(name)!)}`);
  if (subject) metadata.unshift(`Subject: ${subject}`);
  const text = [...metadata, "", message].join("\n");
  if (text.length > MAX_TEXT) throw new Error("The email text exceeds 200,000 characters. Import a shorter message or paste the relevant section.");
  return { title: subject.slice(0, 200) || "Imported email", text };
}
