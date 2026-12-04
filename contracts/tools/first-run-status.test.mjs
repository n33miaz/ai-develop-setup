// Testes do contrato urn:ads:record:first-run-status:1 contra as fixtures douradas e fronteiras da regra C1.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createAjv, loadSchemas } from "./lib.mjs";
import { crossRuleErrors, firstRunStatusErrors } from "./rules.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const URN = "urn:ads:record:first-run-status:1";
const KEY = "record.first-run-status.v1";
const validDir = path.join(root, "golden", KEY, "valid");
const fixture = JSON.parse(fs.readFileSync(path.join(validDir, "01-base.json"), "utf8"));

function validator(patch) {
  const errors = [];
  const ajv = createAjv();
  for (const { schema } of loadSchemas(root, errors)) {
    ajv.addSchema(schema.$id === URN && patch ? patch(structuredClone(schema)) : schema);
  }
  assert.deepEqual(errors, []);
  return ajv.getSchema(URN);
}

const validate = validator();
const mutated = (change) => {
  const copy = structuredClone(fixture);
  change(copy);
  return copy;
};

test("all valid first-run status fixtures pass schema and cross-rules", () => {
  const files = fs.readdirSync(validDir).filter((f) => f.endsWith(".json")).sort();
  assert.ok(files.length >= 3);
  for (const file of files) {
    const data = JSON.parse(fs.readFileSync(path.join(validDir, file), "utf8"));
    assert.ok(validate(data), `${file}: ${JSON.stringify(validate.errors)}`);
    assert.deepEqual(crossRuleErrors(KEY, data), [], file);
  }
  assert.ok(validate(mutated((m) => (m.tools = []))));
});

test("extra C1-forbidden, profile and raw-output fields are rejected everywhere", () => {
  const forbiddenKeys = [
    "email",
    "organization",
    "account_id",
    "user_id",
    "account_alias",
    "credentials_file",
    "stdout",
    "stderr",
    "raw_output",
    "output",
    "message",
    "program",
    "args",
    "env",
    "tok" + "en",
    "api" + "_key",
  ];
  for (const field of forbiddenKeys) {
    assert.equal(validate(mutated((m) => (m[field] = "x"))), false, `root.${field}`);
    for (let i = 0; i < fixture.tools.length; i++) {
      assert.equal(
        validate(mutated((m) => (m.tools[i][field] = "x"))),
        false,
        `tools[${i}].${field}`,
      );
    }
  }
});

test("each state accepts only its own fields and value bounds", () => {
  // observed: accepts 32-bit signed/unsigned exit codes and normalized paths; rejects null optionals and unsafe paths
  for (const code of [-2147483648, -1, 0, 1, 4294967295]) {
    assert.ok(validate(mutated((m) => (m.tools[0].exit_code = code))), String(code));
  }
  for (const badCode of [-2147483649, 4294967296, 1.5, null]) {
    assert.equal(validate(mutated((m) => (m.tools[0].exit_code = badCode))), false, String(badCode));
  }
  for (const opt of ["auth_method", "provider", "plan_type", "config_directory"]) {
    assert.equal(validate(mutated((m) => (m.tools[0][opt] = null))), false, `${opt}: null`);
  }
  for (const badId of ["", "person@example.invalid", "has space"]) {
    assert.equal(validate(mutated((m) => (m.tools[0].auth_method = badId))), false, badId);
    assert.equal(validate(mutated((m) => (m.tools[0].provider = badId))), false, badId);
    assert.equal(validate(mutated((m) => (m.tools[0].plan_type = badId))), false, badId);
  }
  for (const badPath of ["relative/dir", "C:\\profiles\\..", "C:\\profiles\\%APPDATA%", "C:\\profiles\\NUL", "C:\\PROGRA~1\\dir"]) {
    assert.equal(validate(mutated((m) => (m.tools[0].config_directory = badPath))), false, badPath);
  }
  assert.equal(validate(mutated((m) => (m.tools[0].error_code = "E_UNEXPECTED"))), false);

  // unavailable: carries only harness and state
  for (const disallowed of ["exit_code", "logged_in", "error_code", "config_directory"]) {
    assert.equal(validate(mutated((m) => (m.tools[1][disallowed] = 0))), false, `unavailable.${disallowed}`);
  }

  // failed: requires stable error_code and nullable exit_code; rejects missing exit_code, free-form text and logged_in
  assert.ok(validate(mutated((m) => (m.tools[2].exit_code = 137))));
  assert.equal(validate(mutated((m) => delete m.tools[2].exit_code)), false);
  assert.equal(validate(mutated((m) => delete m.tools[2].error_code)), false);
  assert.equal(validate(mutated((m) => (m.tools[2].logged_in = false))), false);
  for (const badErr of ["", "e_lower", "TIMEOUT", "E_RAW: failure details", `E_${"A".repeat(61)}`]) {
    assert.equal(validate(mutated((m) => (m.tools[2].error_code = badErr))), false, badErr);
  }
});

test("the test detects a schema regression that opens tool_status or allows raw failure text", () => {
  const laxOpen = validator((schema) => {
    for (const branch of schema.$defs.tool_status.oneOf) {
      branch.additionalProperties = true;
    }
    return schema;
  });
  const leakedEmail = mutated((m) => (m.tools[0].email = "person@example.invalid"));
  const leakedStderr = mutated((m) => (m.tools[2].stderr = "raw cli failure line"));
  assert.equal(laxOpen(leakedEmail), true);
  assert.equal(validate(leakedEmail), false);
  assert.equal(laxOpen(leakedStderr), true);
  assert.equal(validate(leakedStderr), false);

  const laxError = validator((schema) => {
    delete schema.$defs.error_code.pattern;
    return schema;
  });
  const freeformFailure = mutated((m) => (m.tools[2].error_code = "cli printed unexpected status output"));
  assert.equal(laxError(freeformFailure), true);
  assert.equal(validate(freeformFailure), false);
});

test("duplicate harness entries and oversized tool lists are rejected", () => {
  const dup = mutated((m) => {
    m.tools[1] = { harness: "harness-a", state: "unavailable" };
  });
  assert.ok(validate(dup));
  assert.equal(firstRunStatusErrors(dup).length, 1);
  assert.equal(crossRuleErrors(KEY, dup).length, 1);

  const maxTools = Array.from({ length: 64 }, (_, i) => ({
    harness: `harness-${i}`,
    state: "unavailable",
  }));
  assert.ok(validate(mutated((m) => (m.tools = maxTools))));
  assert.deepEqual(firstRunStatusErrors({ tools: maxTools }), []);
  assert.equal(
    validate(mutated((m) => (m.tools = [...maxTools, { harness: "harness-64", state: "unavailable" }]))),
    false,
  );
});
