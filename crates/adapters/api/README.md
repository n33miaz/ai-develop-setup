# ads-adapter-api

Adapta as chamadas diretas às APIs de provedores ao contrato do núcleo. A chave de API, quando existir, fica no cofre do produto ([ADR 0010](../../../docs/adr/0010-api-key-for-automation-agy-headless-on-demand.md)).

Estado: lógica e transporte de rede, desligados por padrão. O pedido leva só um `KeyHandle`, a referência `<provedor>/<apelido>` do apelido ativo; o `HttpTransport` a resolve no cofre pela porta `ads_core::vault::Vault`, na hora de enviar, e descarta a chave em seguida. Os erros e o `Debug` de configuração, pedido, resposta, resultado da chamada, transporte e `KeyHandle` não mostram texto de conversa, corpo de resposta, chave nem referência de chave.

## O que há aqui

| Parte | Trabalho |
|---|---|
| `config` | Lê [`defaults/api-adapter.toml`](../../../defaults/api-adapter.toml) mais a configuração do usuário e valida: provedores por apelido (URL base HTTPS, modelo, nomes de cabeçalho, preços, versão da tabela de preços, apelidos de chave). |
| `keys` | Valida os apelidos de chave de um provedor e diz qual está ativo. |
| `chat` | Monta o corpo do formato Chat Completions e o devolve (`build_request`, `parse_request_body`); lê a resposta (`parse_response`). Os erros não levam texto do pedido nem da resposta. |
| `transport` | A porta de transporte (`Transport`): recebe o pedido pronto e devolve status e corpo, ou diz se o pedido com certeza não saiu ou se pode ter chegado ao provedor. |
| `http` | O transporte de rede (`HttpTransport`), descrito em [Transporte de rede](#transporte-de-rede). |
| `call` | O fluxo de uma chamada (`run_call`): monta, reserva, envia uma vez e liquida. |
| `spend` | Liga a configuração do adaptador (ligado, teto mensal) à guarda de gasto do núcleo (`ads_core::spend`), que o crate não reexporta: quem a usa depende do núcleo. |
| `usage` | O registro `urn:ads:record:api_usage:3` de uma chamada: alias do provedor, modelo, tokens, custo estimado em micro-dólares e desfecho (`outcome`), sem conteúdo. O chamador o amplia para o `usage_event` do livro-caixa. |

## Fluxo de uma chamada

`run_call` recebe o transporte, a guarda de gasto (num `Mutex`), o provedor, o pedido, o mês e o instante da chamada. A guarda fica travada só para reservar e para liquidar, nunca durante o envio: uma chamada lenta não segura as outras, e as reservas em aberto contam para o teto.

| Como termina (`result`) | Envio | Gasto | Registro |
|---|---|---|---|
| Pedido inválido (`Request`), instante ou provedor que não cabem no registro ou instante fora do mês informado (`Record`), recusa da guarda (`Refused`), mês anterior ao da guarda (`MonthPassed`) | nenhum | nada reservado | não |
| O transporte garante que não saiu (`NotSent`) | uma tentativa | reserva devolvida | não |
| Falha em que o pedido pode ter chegado (`Uncertain`), status fora de 2xx (`Status`), corpo grande demais ou ilegível (`Response`) | um | a reserva | `reserved` / `charged_uncertain`, `charged_error_status` ou `charged_bad_response` |
| Sucesso com contagens e custo representáveis | um | o uso informado, mesmo acima da reserva | `reported` / `succeeded_reported` |
| Sucesso com uso indisponível ou fora do intervalo | um | a reserva | `reserved` / `succeeded_reserved` |

- A contagem de tokens só vale com entrada e saída informadas, nenhuma acima de 9007199254740991 (2^53 − 1, `MAX_TOKEN_COUNT`): o maior inteiro exato do [registro de uso](../../../contracts/README.md). Se alguma contagem ou o custo calculado passar do limite, `run_call` entrega o texto com `usage = None` e liquida pela reserva. Uma reserva fora do intervalo causa `Record` antes do envio. Um número que não cabe em 64 bits sem sinal torna o corpo ilegível (`Response`).
- `max_request_bytes` limita o corpo JSON completo, incluindo os escapes, conforme o padrão e os ajustes em `defaults/api-adapter.toml`. Acima do teto, o adaptador devolve `Request(RequestTooLarge)` antes de reservar gasto ou chamar o transporte.
- O mês e o instante vêm do mesmo momento, e o instante (UTC) tem de cair no mês: o livro-caixa soma pelo mês do registro, que precisa ser o da reserva.
- O resultado traz sempre o gasto do mês corrente da guarda logo após a chamada (sem as reservas de outras chamadas ainda abertas, nem o custo de uma chamada reservada num mês que a guarda já deixou) e, quando há custo, o registro que o chamador grava no livro-caixa, com ou sem falha.
- Não há repetição nem troca de chave. Quem implementa `Transport` não segue redirecionamento, não repete e não lê o corpo além do necessário para saber que passou de `MAX_RESPONSE_BYTES`; um corpo cortado no limite nunca é devolvido como inteiro.
- Um panic no transporte atravessa o fluxo: a reserva continua presa na guarda até ela passar para um mês posterior e não há registro, então uma guarda nova, montada a partir do livro-caixa, não conhece esse valor.
- A guarda dentro do `Mutex` não deve ser substituída com chamadas abertas. Se for, a chamada que teria custo termina em `GuardReplaced`, sem o texto da resposta, com o registro e com o gasto da guarda nova, que não inclui esse custo.
- O registro `urn:ads:record:api_usage:3` traz o campo obrigatório `outcome` com o conjunto fechado de seis valores que distingue os desfechos: `succeeded_reported`, `succeeded_reserved`, `charged_uncertain`, `charged_error_status`, `charged_bad_response` e `charged_guard_replaced`. Uma falha cobrada e um sucesso sem contagem de tokens sempre produzem registros com `outcome` diferentes.

## Transporte de rede

- Só HTTPS, com o TLS e os certificados raiz do sistema (no Windows, Schannel). Uma conexão nova por chamada, sem proxy, sem redirecionamento (um 3xx volta como veio) e sem repetição.
- A chave sai do cofre no nome `api-key/<provedor>/<apelido>` ([cofre](../vault/README.md)). Vale texto ASCII visível, gravado como tal ou em UTF-16LE, o formato das ferramentas de credencial do Windows. Entrada ausente, cofre indisponível ou chave com outro caractere (espaço, CR, LF) terminam em `NotSent` sem abrir conexão. O valor do cabeçalho é apagado da memória depois do envio; a cópia interna da biblioteca HTTP não é.
- `NotSent` só para falhas antes de sair qualquer byte HTTP: URL recusada, nome não resolvido, conexão recusada ou prazo de conexão vencido. Qualquer outra falha é `MaybeSent`.
- O corpo é lido até `MAX_RESPONSE_BYTES` mais um byte; um corpo maior volta com esse tamanho e o fluxo o recusa (`ResponseTooLarge`).
- Os prazos são `connect_timeout_ms` e `request_timeout_ms` em [`defaults/api-adapter.toml`](../../../defaults/api-adapter.toml).
- Os testes usam um servidor local em HTTP simples, por um construtor que só existe nos testes; o caminho TLS não tem teste automatizado.

## Guarda de gasto

A política de autorização e reserva do mês fica no núcleo (`ads_core::spend`). Aqui ficam a conversão do pedido em custo pelo preço do provedor e a classificação do desfecho da chamada.

- Desligada por padrão (`enabled = false`). Ligada sem `monthly_cap_usd`, recusa toda chamada (`NoCap`).
- Antes de cada chamada reserva o pior caso: o tamanho do corpo conta como tokens de entrada e `max_tokens` como saída, ao preço do provedor. A chamada só sai se esse valor cabe no que sobra do teto; com o teto atingido, recusa (`CapReached`).
- Ao fim, `settle` troca a reserva pelo custo real; `release` devolve a reserva de uma chamada que não chegou ao provedor. Resposta com uso indisponível ou fora do intervalo custa a reserva inteira (`cost_basis = reserved`), então omitir a contagem não torna a chamada de graça.
- O mês e o valor já gasto vêm do chamador (do livro-caixa). Guardar o gasto entre execuções não é papel deste crate.
- O mês corrente da guarda é o mais recente com que ela foi montada ou em que recebeu um pedido de reserva. Um mês posterior começa sem gasto e sem reservas. O custo de uma chamada é do mês que a reservou: liquidada ou devolvida depois da virada, ela não muda o mês corrente.
- Relógio voltado para trás não zera nem libera o teto: `authorize` conta a reserva no mês corrente da guarda. `run_call` vai além e não envia uma chamada de mês anterior ao da guarda (`MonthPassed`), porque o registro levaria um mês e a cobrança outro. Isso inclui a chamada que tomou o mês antes da virada e chegou à guarda depois dela, que o chamador pode refazer com o instante atual. Se a guarda avançou por um relógio adiantado, a recusa dura até o relógio alcançar o mês dela ou até a guarda ser remontada.
- Quem remonta a guarda passa o mês mais recente entre o do relógio e o do último registro do livro-caixa, com o total desse mês: uma guarda montada num mês anterior zera o gasto ao avançar.
- O custo é uma estimativa a preço de lista; a fatura do provedor manda.
- A guarda não conhece chaves: o teto e o gasto são do adaptador inteiro. Trocar o apelido ativo não zera nem aumenta o teto. Quem recarrega a configuração só para trocar de chave mantém a mesma guarda, porque uma guarda nova não conhece as reservas em aberto da anterior.

## Várias chaves por provedor

- Cada provedor usa a lista `key_aliases` (a própria ou a geral) e escolhe um apelido em `active_key`. Sem nada configurado, há um apelido só, `default`.
- O cofre do Windows não distingue maiúsculas nos nomes, então a configuração recusa dois provedores cujos apelidos só diferem nisso.
- A configuração recusa lista vazia, com repetição ou com mais de 8 apelidos, apelido fora do formato (1 a 32 letras minúsculas, dígitos, `-` e `_`, começando por letra), `active_key` fora da lista e lista com vários apelidos sem `active_key`.
- A troca é manual: muda-se `active_key` e recarrega-se a configuração. Não há rotação nem troca automática quando uma chamada falha.
- Os erros de apelido apontam o campo e não repetem o valor. A recusa de texto com cara de segredo é uma heurística (prefixos comuns de chave e trechos longos com dígitos), não uma garantia: o apelido é um nome curto, nunca a chave.

## DeepSeek pelo OpenRouter

**Hoje a entrada não responde.** Em 2026-12-08, o modelo `deepseek/deepseek-v4-flash-0731:free` não aparecia na [lista pública de modelos](https://openrouter.ai/api/v1/models) do OpenRouter e a [consulta dos seus pontos de atendimento](https://openrouter.ai/api/v1/models/deepseek/deepseek-v4-flash-0731:free/endpoints) voltava vazia; a lista também não tinha outro modelo DeepSeek `:free`. Confira as duas antes de usar.

A API direta da DeepSeek é paga e não é padrão do produto, assim como o modelo de mesmo nome sem o sufixo `:free`. Modelos gratuitos do OpenRouter têm limite de requisições e podem ser retirados. Essas condições comerciais são externas ao repositório, que não as verifica.

A entrada vai no arquivo de configuração do daemon:

```toml
[api_adapter]
enabled = true
monthly_cap_usd = 1.0

[api_adapter.providers.openrouter]
base_url = "https://openrouter.ai/api/v1"
chat_path = "/chat/completions"
key_header = "Authorization"
key_prefix = "Bearer "
key_aliases = ["default"]
model = "deepseek/deepseek-v4-flash-0731:free"
input_usd_per_mtok = 0.0
output_usd_per_mtok = 0.0
price_version = "openrouter-free-2026-12-08"
```

- A chave não entra no arquivo: ela fica no cofre, em `api-key/openrouter/default` ([como gravar](../vault/README.md)).
- O adaptador falha fechado: uma resposta fora de 2xx encerra a chamada com erro, após um único envio, sem repetição e sem trocar de modelo. A resposta que o OpenRouter dá hoje para este modelo não foi verificada, por falta de uma chamada autenticada.
- Com os preços em zero, `monthly_cap_usd` continua obrigatório, mas nunca é consumido. Quem trocar `model` por um pago precisa preencher os preços no mesmo ato, senão o teto não segura o gasto.
- O daemon ainda não tem comando que dispare a chamada (ver [docs/modules.md](../../../docs/modules.md)).

## Configuração

Todas as chaves estão documentadas em `defaults/api-adapter.toml`; a do usuário só precisa das que muda. O formato é o mesmo para qualquer provedor compatível: o que muda por provedor é a URL base, o modelo, o caminho, o cabeçalho da chave e os preços.

Erros de sintaxe apontam a linha do TOML. Erros de campo apontam a chave quando ela é conhecida. Em `providers[2].model`, por exemplo, o índice indica o segundo provedor na ordem em que aparece no arquivo. O diagnóstico omite apelidos de provedores, chaves desconhecidas e valores.
