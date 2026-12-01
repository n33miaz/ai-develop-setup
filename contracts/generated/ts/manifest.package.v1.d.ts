/* Gerado por tools/gen-ts.mjs a partir de schemas/manifest.package.v1.schema.json. Não edite à mão. */

/**
 * SHA-256 em 64 hexadecimais minúsculos, sem prefixo (formato que o gerador do pacote grava).
 */
export type Sha256 = string;
/**
 * Caminho relativo dentro do zip, em ASCII imprimível com barra normal; sem raiz, barra invertida, caracteres de controle ou inválidos no Windows (: < > " | ? *), segmento vazio, '.' ou '..', segmento terminado em '.' ou espaço, nem nome de dispositivo do Windows.
 */
export type EntryPath = string;

/**
 * Manifesto do pacote. O que acompanha o zip do pacote de instalação: a versão, o nome, o tamanho e o SHA-256 do zip e, para cada arquivo dentro dele, caminho, tamanho e SHA-256 (hexadecimal minúsculo, sem prefixo). O instalador confere o zip e cada arquivo contra este manifesto antes de descompactar; sem SHA-256 não há conferência, então nenhum dos dois pode faltar. A assinatura fica em arquivo à parte, sobre os bytes exatos deste JSON.
 */
export interface ManifestPackageV1 {
  schema: "urn:ads:manifest:package:1";
  version: string;
  archive: {
    name: string;
    size: number;
    sha256: Sha256;
  };
  /**
   * @minItems 1
   */
  files: [
    {
      path: EntryPath;
      size: number;
      sha256: Sha256;
    },
    ...{
      path: EntryPath;
      size: number;
      sha256: Sha256;
    }[]
  ];
}
