import { readFileSync, readdirSync } from 'node:fs'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import standaloneCode from 'ajv/dist/standalone/index.js'

const WIRE_SCHEMAS =
  /^(common\.(queue-task-title|workdir-alias)|command\.(auth\.hello|events\.subscribe|harness\.list|queue\.(add|get|configured|create|start|stop)|approval\.(list|answer)|organize\.(plan|apply)\.response|usage\.get|inbox\.get|session\.)|event\.session\.|contract\.local-api\.server-message)/

export function wireValidators() {
  // Each module holds the validators of the schema files it matches, so that one loaded on
  // demand stays out of the first script.
  const modules = {
    'virtual:wire-validators': WIRE_SCHEMAS,
    'virtual:graph-validator': /^record\.graph\./,
  }
  return {
    name: 'wire-validators',
    resolveId(source) {
      if (Object.hasOwn(modules, source)) return `\0${source}`
    },
    load(source) {
      const wanted = source.startsWith('\0') && modules[source.slice(1)]
      if (!wanted) return
      const directory = new URL('../../contracts/schemas/', import.meta.url)
      const ajv = new Ajv2020({
        strict: true,
        strictRequired: false,
        allowUnionTypes: true,
        code: { source: true, esm: true },
      })
      addFormats(ajv)
      const exports = {}
      for (const file of readdirSync(directory)) {
        if (!file.endsWith('.schema.json')) continue
        const schema = JSON.parse(readFileSync(new URL(file, directory), 'utf8'))
        ajv.addSchema(schema)
        if (wanted.test(file)) {
          exports[schema.$id.replace(/[^a-zA-Z0-9]/g, '_')] = schema.$id
        }
      }
      const imports = new Map()
      const generated = standaloneCode(ajv, exports).replace(
        /require\("([^"]+)"\)(\.default)?/g,
        (_, module, defaultAccess) => {
          if (!imports.has(module)) imports.set(module, `runtime${imports.size}`)
          return imports.get(module) + (defaultAccess ? 'Default' : '')
        },
      )
      return (
        [...imports]
          .map(
            ([module, name]) =>
              `import ${name} from ${JSON.stringify(module + '.js')}; const ${name}Default = ${name}.default ?? ${name};`,
          )
          .join('\n') +
        '\n' +
        generated
      )
    },
  }
}
