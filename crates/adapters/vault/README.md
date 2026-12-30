# ads-adapter-vault

`OsVault` implementa o contrato `ads_core::vault::Vault`. No Windows, guarda credenciais genéricas no Gerenciador de Credenciais do usuário atual, com persistência local entre sessões. Os alvos seguem `urn:ads:vault:<nome>:1` e vêm de `SecretName`. Cada entrada aceita de 1 a 2560 bytes. Guardar substitui o valor anterior, ler retorna `None` se a entrada estiver ausente e remover é idempotente. Em outros sistemas as operações retornam `Unsupported`.

A API nativa fica em um só módulo ([orçamento de unsafe](../../../docs/unsafe.md#ads-adapter-vault-cratesadaptersvaultsrcwindowsrs)). Veja a [ADR 0026](../../../docs/adr/0026-operating-system-vault.md) para a escolha do backend.

A entrada `pairing-key` guarda os 32 bytes da chave estática X25519 desta máquina para a sessão remota, criada no primeiro uso por [`ads_core::pairing_key`](../../core/src/pairing_key.rs). Uma entrada de outro tamanho é recusada e mantida; removê-la faz surgir outra chave e desfaz os pareamentos.

A chave de API de um provedor fica no nome `api-key/<provedor>/<apelido>`, que o adaptador de API resolve a partir do apelido ativo. Para gravá-la sem a interface, no Windows: `cmdkey /generic:urn:ads:vault:api-key/<provedor>/<apelido>:1 /user:ads /pass`, que pede a chave sem ecoá-la.

O teste real necessita de uma sessão Windows com cofre habilitado. A suíte padrão o ignora porque o cofre pode estar indisponível para a sessão do executor de CI. Para exercitar na sessão local:

```sh
cargo test -j 2 -p ads-adapter-vault credential_manager_round_trip -- --ignored
```

O teste gera um nome aleatório `ads-test-…` e instala uma guarda de limpeza após a primeira gravação bem-sucedida.
