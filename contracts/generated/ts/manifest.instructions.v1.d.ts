/* Gerado por tools/gen-ts.mjs a partir de schemas/manifest.instructions.v1.schema.json. Não edite à mão. */

/**
 * Caminho absoluto normalizado. Caminho absoluto literal, já normalizado, no estilo Windows (unidade em maiúscula e barra invertida) ou POSIX (barra normal): um separador só, sem separador no fim (salvo a raiz), sem componente '.' ou '..', sem variável ($ ou %), sem til no começo de componente, sem curinga e sem caminho de rede. A versão 2 recusa também, no estilo Windows, o que é apelido de outro caminho: componente que é nome de dispositivo (CON, PRN, AUX, NUL, COM0 a COM9, LPT0 a LPT9 e os mesmos com ¹, ² ou ³, com qualquer extensão) e nome curto 8.3 (til seguido de dígitos até o fim do nome ou até um ponto).
 */
export type CommonAbspathV2 = string;
export type RuleText = string;

/**
 * Manifesto das camadas de instruções. Os parâmetros de defaults/instructions.toml: o texto comum instalado nos arquivos de instrução de cada ferramenta, o teto de tamanho do texto renderizado, os marcadores do bloco gerenciado, a origem da regra de autoria, a lista de pastas restritas e um alvo por ferramenta. Os valores dos marcadores têm tipo fixo: `projects_root` e `quarantine_dir` são caminhos absolutos (`urn:ads:common:abspath:2`); `authorship_rule` e `restricted_notice` vêm de textos de uma linha deste manifesto (`$defs/rule_text`). Só descreve; não carrega credencial, caminho de pessoa nem conteúdo de ferramenta.
 */
export interface ManifestInstructionsV1 {
  schema: "urn:ads:manifest:instructions:1";
  /**
   * @maxItems 64
   */
  restricted_paths: CommonAbspathV2[];
  restricted_notice: {
    text: RuleText;
  };
  limits: {
    rendered_max_bytes: number;
  };
  common: {
    source: string;
    /**
     * @minItems 1
     * @maxItems 32
     */
    placeholders: [string, ...string[]];
  };
  markers: {
    begin: string;
    end: string;
    version: number;
  };
  authorship: {
    source_file: string;
    source_key: string;
    rules: {
      agent_author: RuleText;
      executor: RuleText;
      none: RuleText;
    };
  };
  /**
   * @minItems 1
   * @maxItems 4
   */
  targets:
    | [
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        }
      ]
    | [
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        }
      ]
    | [
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        }
      ]
    | [
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        },
        {
          id: "claude" | "codex" | "gemini" | "qwen";
          display_name: string;
          file_name: string;
          verified: boolean;
          restricted_notice: boolean;
          restricted_paths_in_text: boolean;
        }
      ];
}
