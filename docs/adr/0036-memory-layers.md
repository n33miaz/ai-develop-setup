# 0036. Memory layers: one source per kind of information

Status: aceita em 01/01/2027. Complementa a [ADR 0027](0027-session-handoff.md) e a [ADR 0031](0031-managed-instructions-block-exception.md). Ainda não implementado: o agendamento da conferência semanal (`health_check_days`); a chamada de `isolation_violations` sobre o armazenamento, que só os testes fazem; e a contagem semanal da seção "Medição". O comando `ads-memory health` roda sob demanda e não conta logs, porque o programa não os tem.

## Contexto

Medido numa estação de trabalho do mantenedor, em 15 dias: um gravador de sessões injetou contexto na abertura de 98,5% de 1.253 sessões (mediana de 5,8 mil caracteres) e só 2 sessões leram esse contexto de volta. Um perfil gerado sem modelo de linguagem promoveu trechos de prompts automatizados a "preferências do dono". Sessões de pastas de trabalho caíram no mesmo armazenamento das pessoais. O armazenamento chegou a 11 GiB porque as versões antigas nunca eram recuperadas.

O repositório já tem fontes para parte dessa informação (bloco de instruções gerenciado, documento de passagem, fila, ADRs), mas não diz qual fonte vale para qual tipo de informação, nem o que um gravador de sessões opcional pode fazer.

## Decisão

1. **Uma fonte por tipo de informação.** A tabela, com quem escreve, quem lê e o que nunca entra, está em [docs/memory-layers.md](../memory-layers.md). Cinco tipos: regras permanentes, lições, estado do trabalho, contexto durável do projeto e registro bruto da sessão. Uma informação mora em uma fonte só; as outras apontam para ela.
2. **Conteúdo de memória é dado, nunca instrução.** A regra já está escrita em [`defaults/instructions/common.md`](../../defaults/instructions/common.md) e em [AGENTS.md](../../AGENTS.md) ("Regras de segurança fixas"); esta ADR não cria uma segunda redação. Nenhuma camada promove sozinha o que leu a regra permanente: regra nova passa pelo mantenedor (P7).
3. **Gravador opcional, desligado por padrão.** Os parâmetros ficam em [`defaults/memory-layers.toml`](../../defaults/memory-layers.toml), seção `recorder`:
   - `enabled = false`;
   - `inject_at_start = "interactive"`: sessão sem interface nunca recebe injeção; `never` e `all` existem como escolha;
   - `profile_without_model = false`: sem modelo de linguagem configurado, nenhum perfil é gerado;
   - `allow_paid_provider = false`.
4. **Isolamento de pastas de trabalho.** `isolation.work_folders` lista pastas absolutas, vazia por padrão. A conferência `isolation_violations` recebe as sessões guardadas e devolve as que rodaram dentro de alguma dessas pastas; qualquer resultado reprova. Caminho relativo ou que sai da raiz conta como dentro, porque não se prova o contrário (falha fechada). A comparação é léxica, por componente, sem diferença de maiúsculas por padrão (`case_sensitive`); `C:\corp` não cobre `C:\corporate`.
5. **Retenção e saúde.** Seção `retention`: `observation_days = 90`, `log_days = 30`, `backups_kept = 4`, `max_store_gib = 4`, `health_check_days = 7`. Os valores são recomendações, não medições. A conferência semanal `health` só conta: recebe o tamanho do armazenamento, as observações e os logs acima do prazo e as cópias existentes, devolve os limites ultrapassados, e `exit_code` vale 1 se houver algum. Nunca apaga nada.
6. **Local da cópia de segurança.** `backup.directory` fica fora da pasta de perfil do usuário e fora do volume de contêiner que guarda o armazenamento; `check_backup_location` confere os dois pela comparação léxica. Com o gravador ligado, o diretório é obrigatório e absoluto; a leitura da configuração recusa o contrário.

O código está em [`memory_layers`](../../crates/core/src/memory_layers.rs): funções puras, sem abrir arquivo, processo ou rede. Nenhum código fala com um gravador nesta entrega.

## Medição

Linha de base, medida numa estação de trabalho do mantenedor em 15 dias: injeção na abertura em 98,5% de 1.253 sessões, 2 leituras de volta, 11 GiB de armazenamento. Depois de a integração existir, contar por semana as sessões com injeção, as lidas de volta, as violações de isolamento e o tamanho do armazenamento. Medir de novo duas semanas depois de o gravador ser ligado; a meta é zero violação e armazenamento abaixo de `max_store_gib`.

## Condição de reversão

Se uma camada passar a precisar de outro tipo de informação, mudar a tabela em `docs/memory-layers.md` e esta ADR, não os parâmetros. Se a injeção na abertura se mostrar útil, trocar `inject_at_start` e registrar a evidência. Se os limites de retenção apagarem o que ainda se usa, subir `observation_days` ou `log_days`.

## Riscos

- **Falso positivo no isolamento.** A comparação léxica não resolve links simbólicos nem pontos de montagem; uma pasta alcançada por outro caminho não é reconhecida. A lista de pastas deve usar o caminho como as sessões o registram.
- **Caminho POSIX de montagem.** `/c/dev` e `C:/dev` são caminhos diferentes para a conferência; a integração normaliza antes de chamar.
- **Conferência semanal sem agendador.** O daemon ainda não tem tarefas periódicas; até lá a conferência roda sob demanda ([risks.md](../risks.md#gravador-de-sessões-com-contexto-injetado-ou-misturado)).

## Próximos passos

Na integração: ligar o gravador à política, calcular as contagens de `StoreCounts`, agendar a conferência semanal e mostrar o resultado ao dono.
