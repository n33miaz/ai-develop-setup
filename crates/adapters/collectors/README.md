# ads-adapter-collectors

Coleta, só em leitura, os dados de uso das ferramentas.

Estado: só a linha de status abaixo; não há coleta de registros. Os registros que ele vai produzir já têm Schema (`record.usage_event`, `record.host_sample`), em [contracts/](../../../contracts/README.md).

## Linha de status

`ads-status-line` lê do stdin o JSON que a ferramenta envia ao comando de status e escreve uma linha:

```
<modelo> | context 173k/250k | switch in 77k
```

O uso vem, nesta ordem, de `context_window.current_usage` numérico; do objeto `current_usage` (`input_tokens` mais os dois campos de cache, sem a saída); ou de `used_percentage` × `context_window_size`. Em formato desconhecido não escreve nada. Usa só os números do JSON: não abre `transcript_path` nem outro arquivo, e não há limite em MB.

Padrões e textos (en, pt-BR) em [defaults/status-line.toml](../../../defaults/status-line.toml), embutidos na compilação; `--budget-tokens <n>` (mínimo 1000) e `--language <tag>` trocam. Opção inválida sai com código 2.

Ainda falta: gravar a configuração em cada ferramenta (com backup e desfazer), incluir o binário no pacote e conferir o comando em cada CLI.
