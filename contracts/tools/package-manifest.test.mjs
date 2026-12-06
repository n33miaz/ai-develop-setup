// Testes do contrato urn:ads:manifest:package:1 contra as fixtures douradas (golden/manifest.package.v1/valid/01-base.json).
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createAjv, loadSchemas } from "./lib.mjs";
import { crossRuleErrors, packageManifestErrors } from "./rules.mjs";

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

test("the fixture manifest passes the schema", () => {
  assert.ok(validate(fixture), JSON.stringify(validate.errors));
  assert.equal(fixture.schema, "urn:ads:manifest:package:1");
});

test("a manifest without sha256 is rejected, for the zip and for each file", () => {
  assert.equal(validate(mutated((m) => delete m.archive.sha256)), false);
  for (let i = 0; i < fixture.files.length; i++) {
    assert.equal(validate(mutated((m) => delete m.files[i].sha256)), false, `arquivo ${i}`);
  }
});

test("an empty, short or prefixed sha256 is rejected", () => {
  for (const bad of ["", "abc", `sha256:${fixture.files[0].sha256}`, fixture.files[0].sha256.toUpperCase()]) {
    assert.equal(validate(mutated((m) => (m.files[0].sha256 = bad))), false, bad);
    assert.equal(validate(mutated((m) => (m.archive.sha256 = bad))), false, bad);
  }
});

test("the test detects a schema that stopped requiring sha256", () => {
  const lax = validator((schema) => {
    schema.properties.archive.required = schema.properties.archive.required.filter((k) => k !== "sha256");
    schema.properties.files.items.required = schema.properties.files.items.required.filter((k) => k !== "sha256");
    return schema;
  });
  const incomplete = mutated((m) => delete m.files[0].sha256);
  assert.equal(lax(incomplete), true);
  assert.equal(validate(incomplete), false);
});

test("paths the generator accepts pass; paths that escape the folder do not", () => {
  for (const ok of ["a b/c d.txt", "bin/ads.exe", ".hidden", "dir/..name", "a..b"]) {
    assert.ok(validate(mutated((m) => (m.files[0].path = ok))), ok);
  }
  for (const bad of ["", "/abs", "C:/x", "c:x", "a\\b", "a//b", "a/", "./a", "a/./b", "..", "a/..", "../a", "a\u0000b"]) {
    assert.equal(validate(mutated((m) => (m.files[0].path = bad))), false, JSON.stringify(bad));
  }
});

test("unknown fields and out-of-range sizes are rejected", () => {
  assert.equal(validate(mutated((m) => (m.signature = "x"))), false);
  assert.equal(validate(mutated((m) => (m.files[0].size = 2 ** 53))), false);
  assert.equal(validate(mutated((m) => (m.files[0].size = 1.5))), false);
});

test("unsafe windows entry_path, control characters, non-ASCII and length > 260 are rejected", () => {
  assert.ok(validate(mutated((m) => (m.files[0].path = "a".repeat(260)))));
  assert.equal(validate(mutated((m) => (m.files[0].path = "a".repeat(261)))), false);
  for (const ok of ["console.txt", "bin/con1.txt", "a.b/c d.txt", "CONIN", "CONOUT", "bin/CONIN$-log.txt", "bin/xCONOUT$.txt"]) {
    assert.ok(validate(mutated((m) => (m.files[0].path = ok))), ok);
  }
  const badPaths = [
    "bin/a\u0001b.txt",
    "bin/a\nb.txt",
    "bin/a\rb.txt",
    "bin/a\u007fb.txt",
    "bin/a\u009fb.txt",
    "bin/ads.exe:stream",
    "bin/C:x",
    "1:x",
    "bin/a<b.txt",
    "bin/a>b.txt",
    'bin/a"b.txt',
    "bin/a|b.txt",
    "bin/a?b.txt",
    "bin/a*b.txt",
    "CON",
    "prn.txt",
    "bin/NUL",
    "bin/AUX.tar.gz",
    "COM0",
    "LPT9.exe",
    "bin/con .txt",
    "bin/ads.exe.",
    "bin/ads.exe ",
    "bin./ads.exe",
    "bin /ads.exe",
    "bin/ação.txt",
    "bin/a\u{1F600}b.txt",
  ];
  for (const bad of badPaths) {
    assert.equal(validate(mutated((m) => (m.files[0].path = bad))), false, JSON.stringify(bad));
  }
});

for (const device of ["CONIN$", "CONOUT$"]) {
  for (const entryPath of [device, `bin/${device.toLowerCase()}.txt`, `bin/CoN${device.slice(3)}.dir/file.txt`]) {
    test(`entry_path rejects Windows console device ${entryPath}`, () => {
      assert.equal(validate(mutated((m) => (m.files[0].path = entryPath))), false);
      assert.ok(validate.errors.some(({ keyword, instancePath }) => keyword === "not" && instancePath === "/files/0/path"));
    });
  }
}

test("duplicate or case-colliding file paths are rejected by crossRule", () => {
  assert.deepEqual(crossRuleErrors("manifest.package.v1", fixture), []);
  assert.equal(
    packageManifestErrors(mutated((m) => (m.files[1].path = m.files[0].path))).length,
    1,
  );
  assert.equal(
    packageManifestErrors(mutated((m) => (m.files[1].path = m.files[0].path.toUpperCase()))).length,
    1,
  );
});

test("archive.name rejects '+' in schema and must match version in crossRule", () => {
  assert.equal(
    validate(mutated((m) => (m.archive.name = "ads-0.1.0-dev.20301231.1+abc1234.zip"))),
    false,
  );
  assert.equal(validate(mutated((m) => (m.archive.name = "ads-..zip"))), false);
  assert.equal(
    packageManifestErrors(mutated((m) => (m.archive.name = "ads-9.9.9.zip"))).length,
    1,
  );
  assert.deepEqual(
    packageManifestErrors(
      mutated((m) => {
        m.version = "1.2.3+deadbeef";
        m.archive.name = "ads-1.2.3.zip";
      }),
    ),
    [],
  );
});
