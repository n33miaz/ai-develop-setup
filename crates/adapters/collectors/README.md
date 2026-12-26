# ads-adapter-collectors

Coleta, só em leitura, os dados de uso das ferramentas.

Estado: só a linha de status abaixo; não há coleta de registros. Os registros que ele vai produzir já têm Schema (`record.usage_event`, `record.host_sample`), em [contracts/](../../../contracts/README.md).

## Linha de status

O pacote do Windows leva o programa na raiz. Instalado, ele fica em `%LOCALAPPDATA%\ai-develop-setup\versions\<versão>\ads-status-line.exe`, em que `<versão>` é o conteúdo do arquivo `%LOCALAPPDATA%\ai-develop-setup\current`; o caminho muda a cada atualização, e a desinstalação o remove junto com a versão. O instalador não altera o `PATH` nem a configuração de nenhuma ferramenta.

`ads-status-line` lê do stdin o JSON que a ferramenta envia ao comando de status e escreve uma linha:

```
<modelo> | context 173k/250k | switch in 77k
```

O uso vem, nesta ordem, de `context_window.current_usage` numérico; do objeto `current_usage` (`input_tokens` mais os dois campos de cache, sem a saída); ou de `used_percentage` × `context_window_size`. Em formato desconhecido não escreve nada. Usa só os números do JSON: não abre `transcript_path` nem outro arquivo, e não há limite em MB.

Os limites vêm da política de orçamento de passagem, em [defaults/handoff-budget.toml](../../../defaults/handoff-budget.toml): a linha mostra o `switch_tokens` do papel escolhido. Papel sem `switch_tokens` (como `short`) mostra o contexto sobre o `warn_tokens` e não fala em troca. Nos demais papéis a linha não sinaliza a passagem do `warn_tokens`. O `mode` de `handoff.toml` não muda a linha.

| Opção | Padrão | Efeito |
|---|---|---|
| `--role <nome>` | `interactive` | Papel da política que define os limites. |
| `--budget-tokens <n>` | o da política | Troca o ponto de troca só nesta linha (mínimo 1000). |
| `--language <tag>` | `en` | Idioma do texto (`en` ou `pt-BR`). |

Papel padrão, idioma e textos ficam em [defaults/status-line.toml](../../../defaults/status-line.toml); os dois arquivos são embutidos na compilação. Opção inválida, inclusive papel que a política não define, sai com código 2. Se a política for inválida, não tiver o papel padrão ou der um limite abaixo de 1000 tokens, a linha fica vazia e o código é 0; `--budget-tokens` continua valendo.

Ainda falta: gravar a configuração em cada ferramenta (com backup e desfazer) e conferir o comando em cada CLI.
