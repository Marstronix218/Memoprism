import { describe, expect, it } from "vitest";
import { parseMail } from "./importMail";

const mail = (value: string) => new TextEncoder().encode(value.replace(/\n/g, "\r\n"));
const plain = "From: Ana <ana@example.com>\nTo: Ken <ken@example.com>\nSubject: Launch checklist\nDate: Fri, 25 Dec 2026 12:00:00 +0900\n\nPlease approve the project scope by Friday.";

describe("parseMail", () => {
  it("imports message metadata and plain text with Windows line endings", () => {
    expect(parseMail(mail(plain))).toEqual({ title: "Launch checklist", text: "Subject: Launch checklist\nFrom: Ana <ana@example.com>\nTo: Ken <ken@example.com>\nDate: Fri, 25 Dec 2026 12:00:00 +0900\n\nPlease approve the project scope by Friday." });
  });

  it("decodes folded UTF-8 and Japanese RFC2047 headers", () => {
    const encoded = btoa(String.fromCharCode(...new TextEncoder().encode("設計確認")));
    const result = parseMail(mail(`From: =?UTF-8?Q?Ana_Mart=C3=ADn?= <ana@example.com>\nSubject: =?UTF-8?B?${encoded}?=\n =?UTF-8?Q?_meeting?=\n\nWe should review the design.`));
    expect(result.title).toBe("設計確認 meeting");
    expect(result.text).toContain("From: Ana Martín <ana@example.com>");
  });

  it("decodes ISO-2022-JP headers and Shift-JIS message bodies", () => {
    const bytes = new Uint8Array([
      ...mail("Subject: =?ISO-2022-JP?B?GyRCRnxLXBsoQg==?=\nContent-Type: text/plain; charset=shift_jis\n\n"),
      0x93, 0xfa, 0x96, 0x7b,
    ]);
    expect(parseMail(bytes)).toEqual({ title: "日本", text: "Subject: 日本\n\n日本" });
  });

  it("decodes UTF-8 quoted-printable text and soft line breaks", () => {
    const result = parseMail(mail("Subject: Plan\nContent-Type: text/plain; charset=UTF-8\nContent-Transfer-Encoding: quoted-printable\n\nReview caf=C3=A9 plans=\n tomorrow."));
    expect(result.text).toContain("Review café plans tomorrow.");
  });

  it("decodes wrapped base64 UTF-8 bodies", () => {
    const encoded = btoa(String.fromCharCode(...new TextEncoder().encode("計画を確認してください。")));
    expect(parseMail(mail(`Subject: Plan\nContent-Transfer-Encoding: base64\n\n${encoded.slice(0, 12)}\n${encoded.slice(12)}`)).text).toContain("計画を確認してください。");
  });

  it("chooses plain text from nested alternatives and skips named and attached parts", () => {
    const eml = [
      "Subject: Project request", 'Content-Type: multipart/mixed; boundary="outer"', "",
      "Mail reader preamble", "--outer", 'Content-Type: multipart/alternative; boundary="inner"', "",
      "--inner", "Content-Type: text/html", "", '<img src="https://example.com/pixel"><p>HTML duplicate</p>',
      "--inner", "Content-Type: text/plain; charset=utf-8", "", "Please prepare the project brief.", "--inner--",
      "--outer", "Content-Type: text/plain", 'Content-Disposition: attachment; filename="private.txt"', "", "Attachment secret",
      "--outer", 'Content-Type: text/plain; name="notes.txt"', "", "Named file secret",
      "--outer", "Content-Type: text/plain", "Content-Disposition: inline; filename*=UTF-8''notes.txt", "", "Encoded file secret",
      "--outer", "Content-Type: text/plain", 'Content-Disposition: attachment; filename="empty.txt"', "", "",
      "--outer", "Content-Type: message/rfc822", "", "From: hidden@example.com", "", "Forwarded attachment",
      "--outer--", "Mail reader epilogue",
    ].join("\n");
    const result = parseMail(mail(eml));
    expect(result.text).toBe("Subject: Project request\n\nPlease prepare the project brief.");
  });

  it("keeps multiple inline plain-text sections in order", () => {
    const eml = "Subject: Plan\nContent-Type: multipart/mixed; boundary=part\n\n--part\nContent-Type: text/plain\n\nFirst request\n--part\nContent-Type: text/plain\n\nFollow-up\n--part--";
    expect(parseMail(mail(eml)).text).toBe("Subject: Plan\n\nFirst request\n\nFollow-up");
  });

  it("reads text parts that omit optional MIME headers", () => {
    expect(parseMail(mail("Subject: Plan\nContent-Type: multipart/mixed; boundary=x\n\n--x\n\nPlain message\n--x--")).text).toBe("Subject: Plan\n\nPlain message");
  });

  it("rejects HTML-only messages with actionable instructions", () => {
    expect(() => parseMail(mail('Subject: Plan\nContent-Type: text/html\n\n<script>alert(1)</script><p>Read me</p>'))).toThrow("Copy the visible message text and paste it into Source text");
  });

  it("rejects empty, invalid and incomplete messages", () => {
    expect(() => parseMail(new Uint8Array())).toThrow("empty");
    expect(() => parseMail(mail("Just some text"))).toThrow("headers");
    expect(() => parseMail(mail("Unknown: hello\n\nSome text"))).toThrow("doesn't contain an email");
    expect(() => parseMail(mail("Subject: Plan\nBroken header\n\nBody"))).toThrow("headers are incomplete");
    expect(() => parseMail(mail("Subject: Plan\n\n"))).toThrow("no readable message");
    expect(() => parseMail(mail("Subject: Plan\nContent-Type: multipart/mixed\n\nBody"))).toThrow("boundary");
    expect(() => parseMail(mail("Subject: Plan\nContent-Type: multipart/mixed; boundary=x\n\n--x\nContent-Type: text/plain\n\nBody"))).toThrow("incomplete");
  });

  it("rejects corrupted transfer encodings and unknown character sets", () => {
    expect(() => parseMail(mail("Subject: Plan\nContent-Transfer-Encoding: base64\n\n%%%"))).toThrow("invalid base64");
    expect(() => parseMail(mail("Subject: Plan\nContent-Transfer-Encoding: quoted-printable\n\nBad =ZZ"))).toThrow("invalid quoted-printable");
    expect(() => parseMail(mail("Subject: Plan\nContent-Transfer-Encoding: nonsense\n\nBody"))).toThrow("unsupported encoding");
    expect(() => parseMail(mail("Subject: Plan\nContent-Type: text/plain; charset=unknown\n\nBody"))).toThrow("unknown text");
  });

  it("limits file size and extracted text instead of silently clipping", () => {
    expect(() => parseMail(new Uint8Array(1024 * 1024 + 1))).toThrow("up to 1 MB");
    expect(() => parseMail(mail("Subject: Plan\n\n" + "a".repeat(200_000)))).toThrow("200,000 characters");
  });

  it("bounds part count and nesting", () => {
    const parts = "Content-Type: multipart/mixed; boundary=p\n\n" + "--p\nContent-Type: text/plain\n\nx\n".repeat(101) + "--p--";
    expect(() => parseMail(mail(parts))).toThrow("too many nested parts");
    let nested = "Content-Type: text/plain\n\nBody";
    for (let i = 0; i < 14; i++) nested = `Content-Type: multipart/mixed; boundary=b${i}\n\n--b${i}\n${nested}\n--b${i}--`;
    expect(() => parseMail(mail(nested))).toThrow("too many nested parts");
  });

  it("doesn't confuse boundary-like text with MIME separators", () => {
    const eml = "Subject: Plan\nContent-Type: multipart/mixed; boundary=part\n\n--part\nContent-Type: text/plain\n\n--part-more\nkeep this\n--part--";
    expect(parseMail(mail(eml)).text).toContain("--part-more\nkeep this");
  });

  it("uses a fallback title and strips control characters", () => {
    expect(parseMail(mail("From: Ana\n\nAn\x00 answer\x07"))).toEqual({ title: "Imported email", text: "From: Ana\n\nAn answer" });
  });
});
