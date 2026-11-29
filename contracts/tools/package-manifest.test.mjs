// O manifesto que tools/package/build_package.py grava contra o Schema urn:ads:manifest:package:1.
// A fixture é a saída real do gerador para uma origem pequena (golden/manifest.package.v1/valid/01-base.json).
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createAjv, loadSchemas } from "./lib.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const fixture = JSON.parse(fs.readFileSync(path.join(root, "golden", "manifest.package.v1", "valid", "01-base.json"), "utf8"));

function validator(patch) {
  const errors = [];
  const ajv = createAjv();
  for (const { schema } of loadSchemas(root, errors)) {
    ajv.addSchema(schema.$id === "urn:ads:manifest:package:1" && patch ? patch(structuredClone(schema)) : schema);
  }
  assert.deepEqual(errors, []);
  return ajv.getSchema("urn:ads:manifest:package:1");
}

const validate = validator();
const mutated = (change) => {
  const copy = structuredClone(fixture);
  change(copy);
  return copy;
};

test("o manifesto da fixture passa no Schema", () => {
  assert.ok(validate(fixture), JSON.stringify(validate.errors));
  assert.equal(fixture.schema, "urn:ads:manifest:package:1");
});

test("manifesto sem sha256 é recusado, no zip e em cada arquivo", () => {
  assert.equal(validate(mutated((m) => delete m.archive.sha256)), false);
  for (let i = 0; i < fixture.files.length; i++) {
    assert.equal(validate(mutated((m) => delete m.files[i].sha256)), false, `arquivo ${i}`);
  }
});

test("sha256 vazio, curto ou com prefixo é recusado", () => {
  for (const bad of ["", "abc", `sha256:${fixture.files[0].sha256}`, fixture.files[0].sha256.toUpperCase()]) {
    assert.equal(validate(mutated((m) => (m.files[0].sha256 = bad))), false, bad);
    assert.equal(validate(mutated((m) => (m.archive.sha256 = bad))), false, bad);
  }
});

test("o teste enxerga um Schema que deixou de exigir sha256", () => {
  const lax = validator((schema) => {
    schema.properties.archive.required = schema.properties.archive.required.filter((k) => k !== "sha256");
    schema.properties.files.items.required = schema.properties.files.items.required.filter((k) => k !== "sha256");
    return schema;
  });
  const incomplete = mutated((m) => delete m.files[0].sha256);
  assert.equal(lax(incomplete), true);
  assert.equal(validate(incomplete), false);
});

test("caminhos como o gerador aceita passam; os que saem da pasta não", () => {
  for (const ok of ["a b/c d.txt", "bin/ads.exe", ".hidden", "dir/..name", "a..b"]) {
    assert.ok(validate(mutated((m) => (m.files[0].path = ok))), ok);
  }
  for (const bad of ["", "/abs", "C:/x", "c:x", "a\\b", "a//b", "a/", "./a", "a/./b", "..", "a/..", "../a", "a\u0000b"]) {
    assert.equal(validate(mutated((m) => (m.files[0].path = bad))), false, JSON.stringify(bad));
  }
});

test("campo desconhecido e tamanho fora do intervalo seguro são recusados", () => {
  assert.equal(validate(mutated((m) => (m.signature = "x"))), false);
  assert.equal(validate(mutated((m) => (m.files[0].size = 2 ** 53))), false);
  assert.equal(validate(mutated((m) => (m.files[0].size = 1.5))), false);
});
