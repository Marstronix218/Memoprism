/**
 * Stands in for llama-server and the 2.5 GB model: same arguments, same Unix
 * socket, scripted answers. It keeps every request in model-requests.jsonl, so
 * a test can check what Memoprism would have told the real model.
 *
 * It says nothing about how good the real model's answers are.
 */
import { appendFileSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";

interface ChatRequest {
  messages: { role: string; content: string }[];
  stream?: boolean;
  response_format?: { json_schema: { schema: Schema } };
}
interface Schema {
  type?: string | string[];
  properties?: Record<string, Schema>;
  enum?: string[];
}

const argument = (name: string) => process.argv[process.argv.indexOf(name) + 1];
const requests = join(process.env.TMPDIR!, "model-requests.jsonl");

/** What it suggests about the person, when at least two numbered rows are about it. */
const FACTS = [
  { about: /kyoto/i, text: "Planning a trip to Kyoto", category: "plan" },
  { about: /sourdough/i, text: "Learning to bake sourdough", category: "skill" },
  { about: /telescope/i, text: "Interested in backyard telescopes", category: "interest" },
];

/** Rows look like "12 | Dec 20 | Title | site". */
function suggestFacts(prompt: string) {
  const rows = [...prompt.matchAll(/^(\d+) \| .*$/gm)].map(([line, number]) => ({ line, number: Number(number) }));
  return {
    facts: FACTS.map(({ about, text, category }) => ({ text, category, rows: rows.filter(({ line }) => about.test(line)).map(({ number }) => number).slice(0, 12) }))
      .filter((fact) => fact.rows.length > 1),
  };
}

/** Which approved facts a question is about. It knows one thing: the Golden Pavilion is in Kyoto. */
function relatedFacts(prompt: string) {
  const [facts, question] = prompt.slice(prompt.lastIndexOf("FACTS:")).split("QUESTION:");
  const kyoto = [...facts.matchAll(/^(\d+)\. .*Kyoto/gm)].map(([, number]) => Number(number));
  return { about: "a question", belongs_to: ["something"], facts: /golden pavilion/i.test(question) ? kyoto : [] };
}

/** The emptiest value a schema allows. */
function empty(schema: Schema): unknown {
  if (schema.enum) return schema.enum[0];
  switch (Array.isArray(schema.type) ? schema.type.at(-1) : schema.type) {
    case "object": return Object.fromEntries(Object.entries(schema.properties ?? {}).map(([key, value]) => [key, empty(value)]));
    case "array": return [];
    case "string": return "";
    case "integer":
    case "number": return 0;
    case "boolean": return false;
    default: return null;
  }
}

function answer({ messages, response_format }: ChatRequest): string {
  const prompt = messages.map((message) => message.content).join("\n");
  const schema = response_format?.json_schema.schema;
  if (!schema) return `Stand-in answer to “${messages.at(-1)!.content}”.`;
  if (schema.properties?.belongs_to) return JSON.stringify(relatedFacts(messages.at(-1)!.content));
  if (schema.properties?.facts) return JSON.stringify(suggestFacts(prompt));
  const value = empty(schema) as Record<string, unknown>;
  if (schema.properties?.profile) {
    value.profile = { summary: "Has been reading about Kyoto and bread.", interests: [], skills: [], activeProjects: ["Sourdough"], patterns: [] };
  }
  return JSON.stringify(value);
}

/** Sends an answer word by word, slowly enough to see it grow, the way llama-server does. */
async function write(response: ServerResponse, content: string) {
  response.setHeader("Content-Type", "text/event-stream");
  const send = (event: unknown) => response.write(`data: ${JSON.stringify(event)}\n\n`);
  for (const word of content.split(/(?<= )/)) {
    send({ choices: [{ index: 0, delta: { content: word } }] });
    await setTimeout(300);
  }
  send({ choices: [], usage: { prompt_tokens: 1, completion_tokens: 1 } });
  response.end("data: [DONE]\n\n");
}

createServer((request, response) => {
  if (request.url === "/health") return void response.end("{}");
  let raw = "";
  request.on("data", (chunk) => { raw += chunk; });
  request.on("end", () => {
    appendFileSync(requests, `${raw}\n`);
    const asked: ChatRequest = JSON.parse(raw);
    const content = answer(asked);
    if (asked.stream) return void write(response, content);
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify({ choices: [{ message: { role: "assistant", content } }], usage: { prompt_tokens: 1, completion_tokens: 1 } }));
  });
}).listen(argument("--host"));
