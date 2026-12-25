# ads-memory

Guarda os registros do gravador de sessões opcional num armazenamento próprio, que o dono pode apagar. O que o gravador pode guardar está em [camadas de memória](../../docs/memory-layers.md) e na [ADR 0036](../../docs/adr/0036-memory-layers.md).

Estado: esqueleto. Os módulos existem e estão vazios; nada é gravado.

| Módulo | Trabalho |
|---|---|
| `schema` | Tabelas e versões do banco. |
| `store` | Abertura do banco e gravação. |
| `delete` | Apagamento, com marca sem conteúdo. |
| `search` | Busca nos registros cifrados, com limite de tempo. |
| `export` | Exportação para o dono. |
| `prune` | Remoção do que passou da retenção. |
| `health` | Contagens da conferência de saúde. |
| `backup` | Cópia de segurança. |
| `recovery` | Chave da memória embrulhada por um código de recuperação. |

O crate não acessa a rede: a [matriz de dependências](../../docs/dependency-matrix.md) proíbe as bibliotecas de rede.
