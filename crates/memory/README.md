# ads-memory

Guarda os registros do gravador de sessões opcional num armazenamento próprio, que o dono pode apagar. O que o gravador pode guardar está em [camadas de memória](../../docs/memory-layers.md) e na [ADR 0036](../../docs/adr/0036-memory-layers.md).

Estado: todos os módulos estão implementados e testados. O `hook` de [`ads-memory-cli`](../memory-cli/README.md) grava, e o gravador vem desligado; `search`, `export`, `delete`, `prune`, `health`, `backup`, `restore` e o código de recuperação (`recovery-code`) têm comando.

| Módulo | Trabalho |
|---|---|
| `schema` | Tabelas e versão do banco. |
| `inspect` | Conferência dos arquivos antes de o SQLite abri-los. |
| `lock` | Travas em arquivos, como a da chave no cofre e a da pasta das cópias. |
| `store` | Abertura do banco, gravação e leitura. |
| `delete` | Apagamento, com marca sem conteúdo. |
| `search` | Busca nos registros cifrados, com limite de tempo. |
| `export` | Exportação para o dono. |
| `prune` | Remoção do que passou da retenção. |
| `health` | Contagens da conferência de saúde. |
| `backup` | Cópia de segurança. |
| `recovery` | Chave da memória embrulhada por um código de recuperação. |

## Abertura

`Store::open` abre ou cria um arquivo SQLite. Quem chama informa o caminho, a pasta privada do usuário, a chave, a normalização de pastas (`MemoryLayersPolicy::folder_name`) e a espera pelo banco ocupado; o crate não lê o cofre nem a política. `default_path` dá o `memory.db` da pasta privada do usuário.

São recusados, sem alterar o arquivo: pasta que, pelo caminho real e já segura, é a privada do usuário ou está dentro dela (menos o `memory.db`), caminho relativo ou de rede, pasta ou arquivo que outra conta alcança, chave errada, arquivo de outro programa, cópia de segurança, nome que o SQLite usa para os arquivos ao lado de um banco, versão mais nova que a do programa e arquivo com objeto a mais, a menos ou diferente.

Os objetos (tabelas, índices, gatilhos e visões) são comparados com os que o esquema daquela versão cria. A lista esperada vem do próprio esquema, montado num banco vazio em memória. A tabela `recovery` só existe depois do primeiro código de recuperação. Uma cópia passa pela mesma conferência antes de ser restaurada.

A conferência vem antes do SQLite, que ao abrir reaplica ou apaga o que outro programa deixou pendente. O começo do arquivo, e o da primeira página no log de escrita (`-wal`), precisam ser deste produto ou de um banco ainda vazio. Um `-journal`, ou um `-wal` ao lado de um arquivo vazio ou ausente, pode ser de outro processo que está criando o banco: a abertura espera por ele até o limite do banco ocupado e depois recusa. O que parece de outro programa, no arquivo ou no log, só é recusado quando uma segunda leitura, depois de uma pausa curta, encontra o mesmo: a primeira pode ter visto uma escrita pela metade. Um cabeçalho incompleto é esperado até o mesmo limite, e o log é lido como o SQLite o recupera, pelo leitor de `ads-storage`: termina no primeiro registro incompleto, da página zero ou que não confere com a soma de verificação, e a confirmação que estiver nele não vale. Um log com tamanho de página ou soma inválidos no cabeçalho, que o SQLite ignora, é como nenhum log. São recusados o arquivo que não é um log, sobre o qual o SQLite escreveria, o log de outra versão do formato e o que tem uma confirmação em páginas de tamanho diferente do banco. Um banco cuja criação só chegou ao log abre normalmente.

## O que fica em claro

| Em claro | Cifrado |
|---|---|
| identificador, sessão, ferramenta, tipo, data, tamanho, origem e chave do projeto | pasta, título e corpo |

Cada valor cifrado é preso à sua linha, à sua coluna e às colunas em claro da linha; valor trocado de lugar não abre. Tipo ou origem fora dos nomes conhecidos também não. O tamanho é conferido depois de abrir.

A chave do projeto é o HMAC da pasta normalizada, com uma chave derivada da chave da memória. Ela permite filtrar por projeto sem guardar o caminho em claro. Registro sem pasta, ou com pasta que não é absoluta, fica sem chave de projeto e só é apagado por sessão ou por período.

## Gravação e leitura

`write` grava o lote inteiro ou nada e conta três casos: gravado, repetido (o identificador já existe) e apagado antes (o identificador tem marca e não volta). `session` lê uma sessão, do evento mais antigo ao mais novo. `count` e `page` filtram por sessão, projeto, ferramenta, tipo, período e origem; `page` devolve do mais novo ao mais antigo, em páginas.

## Apagamento

1. `preview` conta os eventos de uma sessão, de um projeto, de uma pasta ou de um período e devolve um código. Não altera nada. A pasta vale em qualquer grafia e não inclui as subpastas; o período inclui o início e não inclui o fim.
2. `delete` só apaga com esse código. Se a seleção é outra, ou se um evento entrou nela ou saiu dela depois da contagem, o código é recusado.
3. Na mesma transação, cada evento apagado deixa uma marca com o identificador e a data do apagamento, sem conteúdo. Uma falha no meio desfaz tudo.
4. Depois, o log de escrita é esvaziado, para o texto cifrado não ficar nele. Se outro processo segura o log, os eventos já estão apagados, `log_truncated` volta `false` e `truncate_log` tenta de novo. `truncate_log` só responde `true` quando o log inteiro foi para o arquivo.

`prune` remove as marcas com mais de `delete.keep_tombstones_days`; o comando de mesmo nome o chama.

## Tempo da busca

Medição de `tests/search_speed.rs` publicada com a [busca](https://github.com/n33miaz/ai-develop-setup/pull/1073): 400.000 eventos sintéticos em 2.000 sessões, 728 MiB de corpos, arquivo de 1.008 MiB, máquina virtual Linux com 4 processadores (Intel Xeon, 2,10 GHz) e 15 GB, compilação release, arquivo já no cache do sistema, uma execução.

| | `scan` | `memory` |
|---|---|---|
| Montagem do índice | não há | 57,1 s |
| Primeira página, 20 sessões, palavra frequente | 114 ms | 9 ms depois da montagem |
| Última página, mesma palavra | 113 ms | 1 ms depois da montagem |
| Palavra só no evento mais antigo (armazenamento inteiro) | 11,1 s (14,9 s em outra execução) | menos de 1 ms depois da montagem |
| Pico de memória do processo | 17 MiB | 309 MiB |

`scan` é o padrão: para uma busca, `memory` custa cerca de cinco vezes mais e só compensa em várias buscas no mesmo comando. Para medir de novo: `cargo test --release -p ads-memory --test search_speed -- --ignored --nocapture`.

## Código de recuperação

1. `create_recovery_code` cria um código e não grava nada: o código anterior continua valendo.
2. `confirm_recovery_code` recebe o código digitado de volta pelo dono e só então guarda a chave selada por ele. Um código errado não altera nada e pode ser digitado de novo.

O comando `ads-memory recovery-code` faz os dois passos no terminal. Com `backup.recovery_code = "required"`, só um código confirmado libera a cópia e a gravação pelo `hook` (`has_recovery_code`); uma chave selada por um programa anterior à confirmação não conta. Cada cópia abre com o código que valia quando ela foi feita.

## Cópia e restauração

`Store::backup`, que o comando `ads-memory backup` chama, grava uma cópia nova em `backup.directory`, reabre-a, confere a estrutura e lê todos os eventos como a busca os lê; só então remove as cópias deste armazenamento acima de `retention.backups_kept`. A pasta fica fora do perfil do usuário e do volume de contêiner informado por quem chama; o comando não informa nenhum, porque o armazenamento dele é um arquivo do sistema. `Backup` diz onde a cópia está, quantos eventos tem, quantas antigas saíram, se a rotação terminou (`rotated`) e que arquivos uma remoção que falhou deixou (`left`). `backup_outside` também recusa, pelo caminho real, a pasta privada do usuário e as que estão dentro dela: confere antes de criar a pasta e de novo com ela segura, antes de criar qualquer arquivo. Um evento que não abre faz a cópia ser recusada como danificada, e as antigas ficam. Se o armazenamento muda durante a cópia, ela recomeça, até três vezes, e depois é recusada como ocupada.

Só uma cópia roda por vez em cada `backup.directory`: `backup` segura `memory-backup.lock`, nessa pasta, de antes do nome da cópia até o fim da rotação. A trava fica ali porque um armazenamento restaurado em outra pasta reconhece como suas as cópias do original. A segunda chamada espera cerca de 200 ms, é recusada como ocupada e não grava cópia, mas pode ter criado a pasta. O arquivo da trava fica na pasta e não conta como cópia. O próprio arquivo diz que é uma cópia: antes de ganhar o nome final, recebe no cabeçalho um `application_id` só das cópias (`schema::COPY_ID`), que um armazenamento nunca tem. O nome `memory-backup-<data>.db` só escolhe quais arquivos `count_copies` e a rotação olham. Conta como cópia deste armazenamento o que tem essa marca e a conferência de chave dele, e que `restore` aceitaria com a mesma chave; quem responde a isso, para os três, é uma função só: nome da chave igual ao que o armazenamento usa, conferência da chave e todos os eventos legíveis. A que `restore` recusaria não ocupa lugar na rotação, não é contada e não é removida: cabe ao dono apagá-la. Um arquivo sem a marca, como as cópias feitas antes dela existir, também não é contado nem removido, mas `restore` ainda o aceita. A rotação só lê as antigas enquanto alguma pode ter de sair; se há lugar para todas, não lê nenhuma. O armazenamento aberto nunca conta como cópia, seja qual for o nome dele. Um arquivo que a rotação precisa ler e não consegue agora, também porque a chave não veio, não é removido: ela responde `rotated: false`, e a contagem, um erro. A contagem só lê uma pasta que `backup` aceitaria, isto é, absoluta neste sistema e privada do usuário.

`restore`, que o comando `ads-memory restore` chama, põe a chave num cofre vazio antes de dar o nome final ao arquivo e a retira se falhar até ali. A exceção é outro programa ter ocupado esse nome no intervalo: a chave fica, porque aquele armazenamento pode depender dela, e uma nova tentativa a aceita. Depois do nome final, um gravador já pode ter posto um evento no arquivo, e por isso nada mais remove o banco nem a chave: a resposta é um sucesso, com `Restored::flush_failed` em `true` se a gravação da pasta no disco respondeu com um erro (`false` só diz que nenhuma falha foi informada, não que o arquivo está no disco) e, em `Restored::left`, o arquivo temporário que não pôde ser removido. Se outro arquivo já tem o nome dele, `left` fica vazio; se não dá para olhar esse nome, conta como deixado. `Restored::path` é a pasta que foi aberta, mesmo que um link do caminho pedido leve a outra depois. O arquivo restaurado tem a marca de um armazenamento, não a de uma cópia, e por isso pode ter qualquer nome sem que a rotação o remova. Antes disso, lê todos os eventos da cópia como a busca os lê: um que não abre é o erro `Damaged`, e nada fica no destino. Quem chama diz em `KeyEntry::admits` se o cofre vazio pode receber a chave; com `false`, o erro é `KeyNotAdmitted`, sem arquivo nem chave. A cópia de um armazenamento cuja chave tem outro nome que não o de `KeyEntry::key_id` é recusada com `OtherKeyName`, antes de qualquer arquivo ou chave ser gravado: é o nome por que responde o provedor de quem vai abrir o armazenamento restaurado, e não precisa ser igual ao da entrada do cofre, `KeyEntry::name`.

O destino de uma restauração, `store.path` e o destino de uma exportação passam pela mesma conferência: caminho absoluto, em unidade local, que termina no nome do arquivo (sem separador nem `.` depois dele). Na pasta privada do usuário e dentro dela, pelo caminho real, só o lugar usual do armazenamento (`memory.db`) é aceito, e nenhuma exportação. O erro é `Reserved` (`TargetReserved` na exportação). Uma restauração, `Store::open` e `Store::open_existing` também recusam, com `ManagedName`, o nome que termina em `-journal`, `-wal` ou `-shm` (maiúsculas ou não), que o SQLite tomaria por arquivo de outro banco. Uma cópia não abre como armazenamento, seja qual for o nome ou o caminho: o erro é `IsCopy`, que indica o `restore`, e o arquivo fica como estava. A marca é lida antes de o SQLite abrir o arquivo e de novo na conexão aberta, junto com a chave: uma cópia que apareça nesse intervalo também é recusada. A linha de comando confere `store.path` antes, com `check_place`, para responder antes de criar uma chave; a abertura aplica a mesma regra e confere de novo a pasta que segura.

Só uma restauração roda por vez: `restore` segura `memory-restore.lock`, na pasta privada do usuário, até o fim. Da primeira leitura do cofre até o fim, segura também `memory-key.lock`, na mesma pasta, a trava com que o `hook` cria a chave e com que ele e os comandos a leem. O `hook` e os comandos dividem essa trava desde antes de ler a chave até o fim, inclusive enquanto um evento vai para a fila de espera ou sai dela; o `recovery-code` a solta antes de esperar pelo dono. Uma restauração nesse intervalo é recusada como ocupada. Quem não consegue a trava em cerca de 200 ms é recusado; o evento de um `hook` nesse intervalo é contado como perdido. Se o cofre já tem a chave, a restauração nunca a retira e, depois da primeira leitura do cofre, divide `memory-key.lock` com essas leituras. Só durante essa primeira leitura um `hook` ainda espera, e perde o evento se ela passar dos 200 ms.

A cópia temporária que não pôde ser removida é o erro `NotUndone`. No Unix, a remoção renomeia o arquivo para `.ads-remove-*.tmp` antes de apagá-lo; se falhar depois disso, o nome vai em `NotUndone` ou `FileLeft` (exportação) e, para cópias antigas, em `Backup::left`. Nada remove esse arquivo depois. Cada cópia ou restauração remove só o arquivo temporário que ela mesma criou. O que um processo interrompido deixou (`<nome>.<n>-<n>.tmp`) fica, porque só o nome o distinguiria de um arquivo do usuário: cabe ao dono apagá-lo.

Os erros são categorias: nunca trazem conteúdo, caminho nem identificador (o nome `.ads-remove-*` é gerado pela própria remoção). Dano achado na abertura é `NotAMemoryFile`; depois dela, é `Storage(Corrupt)`.

O crate não acessa a rede: a [matriz de dependências](../../docs/dependency-matrix.md) proíbe as bibliotecas de rede.
