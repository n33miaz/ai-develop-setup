# 0040. Native session recorder

Status: aceita em 01/01/2027. Complementa a [ADR 0036](0036-memory-layers.md). Ainda não implementado: o comando de restauração da cópia; a gravação dos registros importados (o [adaptador](../../crates/adapters/memory-import/README.md) só lê e planeja); o comando `spool` (o `hook` já esvazia a fila em espera); o programa no pacote do instalador; e o cofre fora do Windows. Colar os ganchos numa sessão real das ferramentas ainda não foi exercitado.

## Contexto

A ADR 0036 diz o que um gravador de sessões opcional pode fazer, mas não qual gravador, onde ele guarda, o que cifra nem como o dono busca, apaga e recupera. Prompts, comandos e caminhos são os dados mais sensíveis que o produto pode guardar, então essas escolhas vêm antes do código que grava.

## Decisão

1. **Gravador do próprio produto, desligado por padrão.** Recebe os eventos que a ferramenta entrega pelos ganchos documentados dela.
2. **Arquivo próprio, `memory.db`.** Fica na pasta privada do usuário, ou em `store.path`. O registro de auditoria é só-anexo, e a memória precisa poder ser apagada. O apagamento deixa uma marca sem conteúdo por `delete.keep_tombstones_days`, para uma importação ou uma cópia não trazer o registro de volta.
3. **Conteúdo cifrado por coluna ([ADR 0005](0005-column-level-encryption.md)).** Prompt, comando, caminho de arquivo, pasta e texto do assistente. A chave fica no cofre do sistema ([ADR 0026](0026-operating-system-vault.md)), separada da chave do armazenamento. Data, tipo de evento, ferramenta e identificadores ficam em claro.
4. **Busca sem índice em disco.** `search.engine = "scan"` decifra e varre, até `search.time_limit_ms`; a busca que para no limite avisa que está incompleta. `memory` monta o índice só em memória.
5. **Só pastas listadas são gravadas.** `isolation.capture_mode = "allow"` com `capture_folders` vazia não grava nada. `deny` existe como escolha explícita. `work_folders` vence nos dois modos, e o texto que cita uma dessas pastas é descartado (`drop_mentions`). O que não se prova fora conta como dentro. A ordem e as formas de caminho estão em [memory-layers.md](../memory-layers.md#decisão-de-captura).
6. **Ganchos impressos, nunca instalados.** O produto mostra a configuração para o usuário colar; não abre nem altera a configuração da ferramenta.
7. **Nada é injetado na abertura da sessão.** `inject_at_start` continua como política, sem código que a use.
8. **A cópia leva a chave da memória embrulhada por um código de recuperação** (`backup.recovery_code = "required"`). O cofre se perde junto com o perfil do usuário, e sem o código a cópia não abriria. O código é mostrado ao dono e não é guardado pelo produto.

As chaves, os padrões e as faixas estão em [`defaults/memory-layers.toml`](../../defaults/memory-layers.toml). A decisão de captura é função pura em [`memory_layers`](../../crates/core/src/memory_layers.rs); nenhum código grava em disco nesta entrega.

## Opções recusadas

- **Motor externo em contêiner.** Traz serviço permanente, armazenamento fora da cifra do produto e as falhas medidas na ADR 0036.
- **Leitor dos arquivos de sessão das ferramentas.** Proibido pela [ADR 0031](0031-managed-instructions-block-exception.md), item 5.
- **Gravar no registro de auditoria.** Só-anexo: o dono não poderia apagar.
- **Índice de texto em disco.** Repetiria em claro o que a coluna cifra.
- **Índice de palavras com hash.** A frequência de cada hash revela as palavras comuns, e quem adivinha uma palavra confirma se ela aparece.
- **Instalar os ganchos.** Exigiria alterar a configuração da ferramenta, também proibido pela ADR 0031.
- **Cópia sem a chave, ou com a chave em claro.** A primeira não se recupera em outro perfil; a segunda anula a cifra.

## Medição

Quando o gravador existir: eventos gravados e descartados por motivo, tempo da busca com o armazenamento no teto e buscas que pararam no limite. A meta é zero sessão de pasta de trabalho gravada (`isolation_violations`).

## Condição de reversão

Se a busca por varredura passar de `search.time_limit_ms` no uso normal, trocar o padrão para `memory`, com a medição registrada. Se o descarte por citação perder registros úteis, desligar `drop_mentions`. Desligar `recorder.enabled` para a gravação sem apagar o que já existe.

## Riscos

- **Descarte a mais.** A forma com hífens não separa subpasta de nome mais longo, e um texto que só menciona a pasta também é descartado. Perder um registro é preferível a gravar um indevido.
- **Comparação léxica.** Links simbólicos não são resolvidos, como na ADR 0036. As formas de montagem, que a ADR 0036 deixava para a integração, são tratadas por `capture_decision`.
- **Código de recuperação perdido.** Junto com o perfil, torna a cópia ilegível; é o preço de o produto não guardar o código.

## Próximos passos

Tipo neutro do evento, marca de segredos, corte do corpo e nome da chave no cofre; depois o armazenamento, os ganchos, a busca e a cópia.
