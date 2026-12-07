# 0023. Remote session encryption

Status: aceita em 24/11/2026; emendada em 06/12/2026 (troca de chaves híbrida); escolha da biblioteca Noise em aberto

## Contexto

A [ADR 0008](0008-relay-worker-as-first-remote-transport.md) escolheu um relé por Worker, na conta do próprio usuário, como primeiro transporte remoto, e fixou o princípio: cifra de ponta a ponta por protocolo Noise, passkey conferida pelo núcleo dentro do canal cifrado e comandos assinados pelo aparelho. Os contratos já existem: `urn:ads:relay:envelope:1` (o relé só carrega texto cifrado com validade), `urn:ads:relay:device:1` (o relé só guarda identificador opaco e chave pública de 32 bytes) e `urn:ads:command:request:1` (comando remoto exige `device_id`, assinatura de 64 bytes, `nonce`, `counter` e `expires_at`). A API local recusa `origin: "remote"` ([ADR 0020](0020-local-api-authentication.md)).

Resta escolher a biblioteca Noise que implementa o canal no PC e no celular.

O relé carrega o texto cifrado. Quem o opera ou o compromete pode guardar esse tráfego hoje e decifrá-lo no futuro com um computador quântico ("guardar agora, decifrar depois"). A tabela 4 do [NIST IR 8547](https://csrc.nist.gov/pubs/ir/8547/final) descontinua a troca de chaves por curva elíptica (ECDH) depois de 2030 e a proíbe depois de 2035; a seção 4.1.2 admite que a orientação por aplicação exija migração antes disso, justamente por causa desse ataque, e a seção 3.2.1 permite a troca de chaves híbrida pela combinação genérica da SP 800-56C. A sessão remota ainda não foi implementada, então adotar a troca híbrida agora custa só esta decisão; depois de publicada, exigiria migrar aparelhos já pareados.

## Decisão

1. **Canal.** Padrão Noise entre o núcleo e o aparelho, com chaves estáticas X25519 dos dois lados, AEAD ChaCha20-Poly1305 e hash BLAKE2s ou SHA-256. Na inscrição, o padrão `XX` (nenhum lado conhece o outro ainda); depois, `IK` (o aparelho já conhece a chave estática do núcleo). O relé só vê os quadros do handshake e os envelopes cifrados.
   - **Troca de chaves híbrida (emenda de 06/12/2026).** O handshake combina X25519 com ML-KEM-768 (FIPS 203), nunca ML-KEM sozinho; as duas contribuições entram na derivação da chave da sessão (combinação genérica da SP 800-56C), de modo que a chave só cai se as duas primitivas caírem. O núcleo recusa o par que ofereça só X25519: não há retorno ao modo clássico nem negociação para baixo.
   - **Assinaturas Ed25519 ficam como estão.** O comando assinado tem validade curta (padrão proposto de 60 segundos, configurável, item 4) e o que a assinatura protege não serve a quem o guardar para depois: um computador quântico futuro não consegue falsificar um comando já vencido, nem reaproveitá-lo (`nonce`, `counter` e `expires_at`). Não há nada a guardar agora para decifrar depois; a assinatura pós-quântica fica para quando o NIST IR 8547 a exigir para essa aplicação.
2. **Pareamento por QR.** O PC mostra um QR com o endereço do relé, a chave pública estática do núcleo e um código de uso único com validade curta (padrão proposto: 5 minutos). O celular lê o QR, abre o handshake e manda o código dentro do canal. O núcleo mostra no PC um código curto derivado do hash do handshake, e o aparelho só é inscrito depois que o mantenedor confirma no PC que o código é igual ao do celular. O código de uso único é consumido na primeira tentativa, certa ou errada.
3. **Passkey dentro do canal.** Depois do handshake, o aparelho prova a passkey (WebAuthn) ao núcleo dentro do canal cifrado. O relé nunca vê a passkey nem participa da conferência. A passkey fica ligada ao endereço do Worker (ADR 0008).
4. **Comandos assinados.** Cada comando remoto leva assinatura Ed25519 do aparelho sobre a serialização canônica do comando, com `nonce` aleatório, `counter` estritamente crescente por aparelho e `expires_at` curto (padrão proposto: 60 segundos). O núcleo recusa assinatura inválida, contador repetido ou menor que o último aceito, `nonce` já visto dentro da validade e comando vencido. O contador aceito é persistido antes de executar.
5. **Mesma biblioteca no celular.** A PWA usa a mesma implementação do PC compilada para WASM, para os dois lados não divergirem. A escolha da biblioteca Noise fica em aberto; a alternativa é uma implementação própria em TypeScript conferida contra os mesmos vetores de teste.
6. **Revogação.** O mantenedor revoga um aparelho no PC; o núcleo apaga a chave pública dele e recusa qualquer comando seguinte. O relé recebe só a remoção do registro.
7. **Parâmetros (P8).** Validade do código de pareamento, validade do comando e número máximo de aparelhos ficam na configuração do núcleo. Padrão Noise, primitivas (inclusive a troca híbrida e a recusa de par só clássico) e a confirmação no PC não são parâmetros: afrouxá-los desfaz a proteção.

## Bibliotecas candidatas

Licença declarada no crates.io, consulta em 19/11/2026. Licença do arquivo `LICENSE` de cada repositório: **não verificado**.

| Uso | Biblioteca | Versão | Licença declarada | Situação na lista de `deny.toml` |
|---|---|---|---|---|
| Noise | `snow` | 0.10.0 | Apache-2.0 OR MIT | permitida |
| Noise (alternativa) | `clatter` | 2.3.0 | MIT | permitida |
| Assinatura | `ed25519-dalek` | 3.0.0 | BSD-3-Clause | permitida |
| Troca de chaves | `x25519-dalek` | 3.0.0 | BSD-3-Clause | permitida |

Critério da escolha do Noise, dado o handshake híbrido:

- `clatter` 2.3.0 declara extensões pós-quânticas (`HybridHandshake`, ML-KEM do RustCrypto, `no_std`); nenhuma auditoria publicada foi encontrada.
- `snow` 0.10 não tem ML-KEM, mas tem auditoria publicada.
- A biblioteca precisa oferecer X25519 + ML-KEM-768 no mesmo handshake. Uma que só ofereça X25519 só serve se a parte híbrida for composta por fora do Noise, o que pede nova revisão desta ADR.

**Não verificado no `clatter`:** compilação para `wasm32-unknown-unknown`; tamanho resultante; licença conferida contra o `deny.toml`; auditoria publicada; e se o conjunto exato X25519 + ML-KEM-768 está disponível.

**Não verificado nas demais:** compilação dessas bibliotecas para `wasm32-unknown-unknown` e o tamanho resultante; suporte a Ed25519 no WebCrypto dos navegadores do celular; auditoria de segurança publicada de cada uma; serialização canônica do comando para assinatura (a definir junto com o contrato).

## Riscos

Detalhes, dono, teto e plano B em [risks.md](../risks.md#remoto-e-provedores).

- **O Worker serve a própria PWA.** Se a conta do Worker for comprometida, ele pode entregar JavaScript adulterado ao celular, que então lê o que decifra e assina o que quiser. A cifra de ponta a ponta não protege contra quem entrega o código do cliente. Mitigação a desenhar: PWA instalada e fixada por versão, com conferência de integridade do pacote, e confirmação no PC para ação destrutiva vinda do remoto.
- **Comando repetido.** Mitigado por `nonce`, `counter` e `expires_at`, já exigidos pelo `command.request`; depende de o núcleo persistir o contador antes de executar.
- **Pareamento interceptado.** Quem fotografa o QR tem o código por poucos minutos; a confirmação do código derivado no PC barra a inscrição de outro aparelho.
- **Guardar agora, decifrar depois.** Quem opera ou compromete o relé guarda os envelopes e os decifra com um computador quântico. Mitigada pela troca híbrida X25519 + ML-KEM-768, sem retorno ao modo clássico. Depende de a biblioteca escolhida oferecer esse conjunto exato.
- **Aparelho roubado.** A passkey pede desbloqueio do aparelho; a revogação no PC corta o acesso.

## Consequências

- `crates/e2e` implementa o canal; o núcleo confere passkey e assinatura; `crates/adapters/relay` só transporta envelopes. `remote.transport = none` continua o padrão (ADR 0008).
- Os módulos de canal, conferência de assinatura e inscrição de aparelho entram na lista de módulos de segurança do `CONTRIBUTING.md`.
- Vetores de teste comuns ao PC e ao celular: handshake, assinatura, recusa de contador repetido, de comando vencido e de aparelho revogado.
- Testes previstos da troca híbrida: handshake híbrido completo (X25519 + ML-KEM-768) entre núcleo e aparelho; recusa de par que ofereça só X25519; vetores do handshake híbrido comuns ao PC e ao celular.

## Condição de reversão

Trocar a biblioteca se uma auditoria ou aviso de segurança apontar falha sem correção, se ela não compilar para WASM com tamanho aceitável, ou se a licença conferida no repositório divergir da declarada. Rever a troca híbrida se uma falha prática no ML-KEM-768 for publicada (a parte X25519 continua protegendo contra ataque clássico) ou se a biblioteca escolhida não oferecer o conjunto X25519 + ML-KEM-768. Rever o desenho inteiro se a passkey não puder ser conferida pelo núcleo dentro do canal.
