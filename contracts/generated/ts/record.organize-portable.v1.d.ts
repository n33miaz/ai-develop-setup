/* Gerado por tools/gen-ts.mjs a partir de schemas/record.organize-portable.v1.schema.json. Não edite à mão. */

/**
 * Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
 */
export type EntryName = string;

/**
 * Organização aprovada sem caminhos da máquina. Os movimentos que o dono aprovou num plano de organização, só pelo nome do arquivo e pela categoria, para levar a outra máquina. Não traz pasta, caminho, identificador de plano nem consentimento: quem importa escolhe a pasta, faz um ensaio novo e consente item a item.
 */
export interface RecordOrganizePortableV1 {
  version: 1;
  /**
   * @minItems 1
   * @maxItems 10000
   */
  items: [
    {
      source: EntryName;
      category: EntryName;
    },
    ...{
      source: EntryName;
      category: EntryName;
    }[]
  ];
}
