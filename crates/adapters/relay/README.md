# ads-adapter-relay

Adapta o transporte do relé remoto ao contrato do núcleo.

Estado: transporte por WebSocket, sem relé publicado nem ligação no daemon. Decisão do transporte na [ADR 0008](../../../docs/adr/0008-relay-worker-as-first-remote-transport.md); Schemas em [contracts/](../../../contracts/README.md#relé).

- `RelayTransport` é a porta que uma conexão com o relé implementa: entrega um envelope (`urn:ads:relay:envelope:1`) e busca os que esperam por um aparelho, até um limite. Erros não levam endereço nem texto cifrado. Quando o relé entrega por conta própria, um envelope pode sair da caixa sem ser lido; a porta não garante a entrega.
- `WebSocketRelay` implementa essa porta sobre uma conexão que o chamador abre, com um envelope por mensagem de texto. Fora da máquina, o chamador faz o TLS. A primeira falha encerra a conexão.
- `remote_command` lista os comandos que um aparelho remoto pode pedir: `queue.create`, `queue.stop` e, só com `allow_approvals` ligado, `approval.answer`. Não autoriza nada: assinatura, `nonce`, `counter`, `expires_at`, parâmetros, dono da fila e aprovação pendente são conferidos pelo núcleo.
- `RelayLink` liga um aparelho local ao transporte. No envio, recusa envelope com outro remetente, endereçado a si mesmo ou com texto cifrado acima do teto, antes de chegar ao transporte. No recebimento, descarta e conta o que veio para outro aparelho, o que ele mesmo mandou, o que passa do teto e o que excede o limite pedido.
- O adaptador mede só endereço e tamanho: nunca decodifica, decifra nem registra o texto cifrado. Cifra, assinatura e validade ficam com a sessão cifrada ([`crates/e2e`](../../e2e/README.md)).
- Parâmetros em [`defaults/relay.toml`](../../../defaults/relay.toml): `max_ciphertext_bytes`, `oversized_room_bytes`, `max_frames_per_receive` e `allow_approvals` (padrão `false`). Chave desconhecida, de outro tipo ou fora da faixa é recusada.

Falta: o Worker publicado, a inscrição do aparelho, a ligação no daemon e o parâmetro `remote.transport` (desligado por padrão). Os testes usam um relé falso em memória (`tests/link.rs`) e um relé local em loopback (`src/tests.rs`).
