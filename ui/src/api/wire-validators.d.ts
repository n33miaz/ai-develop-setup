declare module 'virtual:wire-validators' {
  const validators: Record<string, (value: unknown) => boolean>
  export = validators
}
declare module 'virtual:graph-validator' {
  const validators: Record<string, (value: unknown) => boolean>
  export = validators
}
