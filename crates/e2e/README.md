# ads-e2e

Sessão cifrada de ponta a ponta do transporte remoto, usada pelo PC e pela PWA. Decisões nas ADRs [0008](../../docs/adr/0008-relay-worker-as-first-remote-transport.md) e [0023](../../docs/adr/0023-remote-session-encryption.md).

Estado: parcial e sem consumidor. Há a ordem do handshake, o formato dos quadros e a proteção dos dados. **Não há acordo de chaves**: a biblioteca Noise segue em aberto na ADR 0023, então a crate ainda não estabelece um canal seguro. Também faltam o pareamento e os vetores comuns com a PWA. A chave estática desta máquina fica no cofre do sistema ([`ads_core::pairing_key`](../core/src/pairing_key.rs)), ainda sem consumidor. O crate não faz rede nem acessa arquivos.

## Contrato

- `KeyAgreement`: a metade criptográfica do handshake, a implementar sobre a biblioteca escolhida. Ela autentica o par, recusa mensagem adulterada, gera chaves novas a cada execução e cumpre a troca híbrida da ADR 0023; a crate não tem como conferir isso.
- `Handshake`: alterna as mensagens, começando pelo iniciador. Um quadro recusado antes de chegar ao acordo (fora de vez, repetido, grande demais) não muda nada; uma recusa do acordo descarta o handshake.
- `Session`: ChaCha20-Poly1305, uma chave e um contador por direção. `seal` devolve o quadro; `open` devolve o texto em claro. Quadro recusado não avança o contador. Chaves iguais nas duas direções são recusadas.

Quem escreve a última mensagem do handshake só sabe que o par está presente quando um quadro de dados dele abre.

## Quadro

`versão (1 byte, valor 1) | tipo (1 byte: 1 handshake, 2 dados) | sequência (8 bytes, big endian) | corpo`

O transporte delimita os quadros. Nos quadros de dados, os 10 bytes de cabeçalho são dados associados da cifra, o nonce segue o formato do Noise (4 bytes zero e a sequência em little endian) e o corpo é o texto cifrado com a etiqueta de 16 bytes.

## Parâmetros

[`defaults/e2e.toml`](../../defaults/e2e.toml): tamanhos máximos, quadros que podem faltar (padrão 0) e quadros por direção. Quem monta a sessão carrega o texto com `Limits::from_toml`; `DEFAULT_LIMITS` traz o padrão embutido.

## Testes

`cargo test -p ads-e2e`. `tests/relay_stub.rs` leva os quadros em envelopes do relé por uma caixa postal em memória. O acordo de chaves dos testes é um substituto roteirizado, sem segurança: cobre ordem, formato, adulteração, repetição e chave errada nos dados, não a autenticação do handshake.
