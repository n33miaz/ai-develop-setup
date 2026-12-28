import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// The core type is the source of truth: these tests fail when the schema drifts from it.
const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const schema = JSON.parse(read("../schemas/record.graph.v1.schema.json"));
const core = read("../../crates/core/src/graph.rs");

const body = (declaration) => {
  const match = core.match(new RegExp(`pub ${declaration} \\{([^}]*)\\}`));
  assert.ok(match, `${declaration} not found in graph.rs`);
  return match[1].replace(/\/\/.*$/gm, "");
};
const variants = (name) => [...body(`enum ${name}`).matchAll(/^\s*(\w+)/gm)].map((m) => m[1]);
const fields = (name) => [...body(`struct ${name}`).matchAll(/pub (\w+):/g)].map((m) => m[1]);
const snake = (name) => name.replace(/(?<=[a-z])(?=[A-Z])/g, "_").toLowerCase();

const node = schema.properties.nodes.items;
const edge = schema.properties.edges.items;

test("node kinds match the core", () => {
  assert.deepEqual(node.properties.kind.enum, variants("NodeKind").map(snake));
});

test("edge kinds are contains plus every link kind of the core", () => {
  assert.deepEqual(variants("EdgeKind"), ["Contains", "Reference"]);
  assert.deepEqual(edge.properties.kind.enum, ["contains", ...variants("LinkKind").map(snake)]);
});

test("graph, node and edge fields match the core", () => {
  assert.deepEqual(Object.keys(schema.properties), ["version", ...fields("Graph")]);
  assert.deepEqual(Object.keys(node.properties), fields("Node"));
  assert.deepEqual(Object.keys(edge.properties), fields("Edge"));
});

test("every omission counter of the core is required", () => {
  const omitted = schema.properties.omitted;
  assert.deepEqual(Object.keys(omitted.properties), fields("Omitted"));
  assert.deepEqual(omitted.required, fields("Omitted"));
});

test("limits cover the largest graph the core policy allows", () => {
  const limit = (name) =>
    Number(core.match(new RegExp(`bounded::<_, \\d+, ([\\d_]+)>"\\)\\]\\s*${name}:`))[1].replace(/_/g, ""));
  assert.equal(schema.properties.nodes.maxItems, limit("max_nodes"));
  assert.equal(schema.properties.edges.maxItems, limit("max_edges"));
  assert.equal(schema.$defs.node_index.maximum, limit("max_nodes") - 1);
  assert.equal(schema.$defs.node_id.maxLength, limit("max_id_bytes"));
  assert.equal(schema.$defs.source_path.maxLength, limit("max_id_bytes"));
});

test("the golden graph covers every kind", () => {
  const golden = JSON.parse(read("../golden/record.graph.v1/valid/01-all-kinds.json"));
  const used = (items) => new Set(items.map((item) => item.kind));
  assert.deepEqual(used(golden.nodes), new Set(node.properties.kind.enum));
  assert.deepEqual(used(golden.edges), new Set(edge.properties.kind.enum));
});
