# 0031. Managed block in tool instructions files

Status: aceita em 03/12/2026. Substitui em parte a [ADR 0022](0022-account-profile-folders-and-automatic-switching.md): abre uma exceção à proibição de abrir, conferir e criar arquivos dentro da pasta de configuração de uma ferramenta. Usada pelo módulo `instructions` do `ads-adapter-fs`.

## Contexto

Cada ferramenta de IA de terminal carrega um arquivo global de instruções em toda sessão, e esse arquivo fica na própria pasta de configuração da ferramenta (ver [tools.md](../tools.md)). Para levar as mesmas regras de trabalho a todas as ferramentas e contas, o produto precisa gravar nesse arquivo. A regra C1 do [AGENTS.md](../../AGENTS.md) e a ADR 0022 proíbem hoje abrir, listar ou conferir qualquer arquivo dentro da pasta. Mantidas à mão, as cópias divergem entre si, e a ferramenta segue o texto velho sem aviso.

## Decisão

1. **Alvos fechados.** O produto pode ler e gravar só estes arquivos, um por pasta, com o nome fixo no adaptador (nunca vindo da configuração):

   | Ferramenta | Arquivo | Pasta |
   |---|---|---|
   | Claude Code | `CLAUDE.md` | `~/.claude` ou uma pasta de perfil |
   | Codex | `AGENTS.md` | `~/.codex` ou uma pasta de perfil (`CODEX_HOME`) |
   | Antigravity | `GEMINI.md` | `~/.gemini` |

   A pasta vem da configuração do produto, com caminho absoluto registrado pelo usuário; nunca é herdada do ambiente nem descoberta por busca. Uma pasta de perfil do Claude Code só entra depois que [tools.md](../tools.md) registrar, com fonte, que a ferramenta carrega o arquivo dali. Outra ferramenta ou outro nome pede o mesmo registro e uma ADR nova.
2. **Só o bloco gerenciado muda.** O bloco começa em `<!-- ads:begin instructions vN -->` (`N` é a versão do formato) e termina em `<!-- ads:end -->`. Para achar os marcadores e copiar o arquivo é preciso lê-lo inteiro, mas o que está fora do bloco fica byte a byte como estava.
   - Sem nenhum marcador: o bloco é acrescentado ao fim.
   - Arquivo ausente: é criado só com o bloco. A pasta nunca é criada por esta exceção.
   - Marcador sem par, repetido, fora de ordem ou de versão que o produto não conhece: nada é gravado e o usuário é avisado.
3. **Cópia antes, nunca apagar.** Antes de mudar um arquivo existente, o produto grava ao lado dele a cópia `<arquivo>.antes-AAAA-MM-DD`, criada de forma exclusiva. Se o nome já existir, usa `<arquivo>.antes-AAAA-MM-DD-2`, `-3` e assim por diante, com um teto; nunca sobrescreve nem relê uma cópia. Se a cópia falhar, nada é gravado. O produto não apaga o arquivo nem as cópias.
4. **Sem seguir links.** Se o alvo for link simbólico, junção ou outro ponto de reanálise, não for um arquivo comum ou tiver mais de um vínculo físico, o produto recusa sem abrir o conteúdo. O mesmo vale para a pasta registrada quando ela for um link. A conferência é feita sobre o arquivo que será de fato aberto, sem janela para troca entre conferir e abrir.
5. **Nada além disso.** Continua proibido listar a pasta e ler, gravar ou conferir login, credencial, configuração, histórico, sessão ou qualquer outro arquivo dela, inclusive um que mude qual arquivo de instruções a ferramenta carrega.
6. **Ensaio e consentimento.** A escrita começa desligada, sem nenhum alvo registrado. O padrão é o ensaio, que mostra a mudança do bloco e não grava. Aplicar pede confirmação sobre a lista de alvos; se o arquivo mudou desde o ensaio, nada é gravado; depois de gravar, o produto relê e confere. Conferir se o bloco instalado ainda é o esperado usa a mesma leitura, sem gravar, e não autoriza criar tarefa recorrente (R6).
7. **Conteúdo é dado.** O que o produto lê nunca é executado nem tratado como instrução, e o texto fora do bloco não vai para log, banco, tela, rede ou outro arquivo além da cópia. Registros guardam só o alvo, o resultado e o hash. O bloco nunca leva segredo.

## Alternativas

- **Manter a C1 sem exceção e o usuário colar o texto.** Não toca na pasta, mas cada atualização vira trabalho manual em cada ferramenta e conta, e as cópias divergem.
- **Arquivo numa pasta acima das pastas de trabalho.** Não precisa da exceção, mas não vale para todas as ferramentas: Codex e Antigravity param na raiz do repositório.
- **Arquivo gerenciado na pasta do sistema.** Só uma das ferramentas o documenta, pede administrador e expõe o texto de um usuário aos outros.
- **Arquivo à parte, importado pelo global.** Não há import documentado em todas, e ligar o import ainda exigiria editar o global.
- **Passar as regras só a cada tarefa aberta pelo produto.** Não alcança as sessões que o usuário abre direto na ferramenta.
- **Liberar a pasta inteira para leitura.** Daria acesso a credenciais sem necessidade.

## Impacto na ADR 0022

- A proibição de abrir, conferir e criar arquivos dentro da pasta passa a ter uma exceção: o arquivo de instruções da tabela e as cópias dele. Listar a pasta e tocar em material de autenticação continuam proibidos.
- A condição de reversão da ADR 0022 sobre ler arquivo da pasta não é disparada pelo acesso feito dentro desta exceção.
- Escolha de pasta de perfil, login fora do produto, observação pelo comando de status e troca de conta não mudam. A exceção para coletores de uso, citada na ADR 0022, continua sem decisão.

## Consequências

- O texto gravado passa a orientar o agente em toda sessão da ferramenta: um erro no bloco se espalha. O risco, o teto e o plano B estão em [risks.md](../risks.md#bloco-de-instruções-na-pasta-da-ferramenta).
- O Codex usa o `AGENTS.override.md` da mesma pasta no lugar do `AGENTS.md`. Como o produto não confere outro arquivo, nesse caso o bloco é ignorado sem aviso.
- O usuário que colou segredo no arquivo de instruções passa a ter o segredo também na cópia, na mesma pasta; a cópia não pode ter permissão mais aberta que a do original.
- As cópias se acumulam; limpá-las é ação do usuário.
- A implementação traz testes com pastas falsas: arquivo sentinela que reprova qualquer acesso fora dos alvos, texto fora do bloco intacto, ensaio sem escrita, recusa de link e de marcador inválido.
- O bloco carrega em toda sessão e ocupa contexto, então deve ser curto. O Codex limita a soma dos arquivos de instruções ([tools.md](../tools.md)); se o global entra nessa soma não está verificado.
- Desfazer é restaurar a cópia ou retirar o bloco à mão.

## Condição de reversão

Voltar a C1 sem exceção e retirar a gravação se o produto abrir, listar ou conferir outro arquivo dessas pastas, mudar texto fora do bloco, gravar sem cópia ou sem confirmação, ou se um fornecedor publicar termos contra a edição desse arquivo por software de terceiros. Se só uma ferramenta mudar o nome ou o uso do arquivo, ela sai da tabela.
