# 0032. Host tuning defaults for agent executors

Status: proposta; aguarda aceite do mantenedor. Nenhum módulo lê os parâmetros ainda.

## Contexto

Os executores de agentes rodam no mesmo computador que o usuário usa. Medições num notebook Windows 11 (i7-12650H, 20 GB de RAM, dezembro de 2026):

- **Prioridade.** Executores iniciados pelo Agendador de Tarefas herdam a prioridade 7 (BelowNormal). Na CPU híbrida, isso prendeu as compilações aos 4 núcleos de eficiência (100%) enquanto as 12 threads de desempenho ficaram perto de 21%. Subir os executores para Normal fora do horário de trabalho dobrou o uso dos núcleos de desempenho (17% para 34%).
- **Memória.** Cada árvore de executor usa cerca de 0,5 GB quando leve e cerca de 2,0 GB no pico, com testes de Rust ou .NET. Com 3,5 GB livres no horário de trabalho, os aplicativos do usuário continuam abrindo; fora dele, 1 GB livre bastou.
- **Compilação.** `CARGO_BUILD_JOBS=2` limita as compilações em paralelo a duas quando o limite vem de arquivo de configuração do repositório; um `-j` explícito na linha de comando tem precedência sobre a variável.
- **Custo.** Execuções sem o percentual de cota registrado no início e no fim não podem ter o custo calculado por PR.
- **Cota.** Execuções de classe gratuita de 140 e 209 minutos desperdiçaram vagas. Uma execução do modelo mais caro por vez e por conta Pro evita gastar a janela de 5 horas em minutos.
- **Disco.** O Dev Drive não deu ganho mensurável com menos de 150 GB livres e com a pasta de desenvolvimento já excluída do antivírus.

## Decisão

1. Os ajustes ficam em [`defaults/host-tuning.toml`](../../defaults/host-tuning.toml), uma chave por escolha, com padrão recomendado e descrição (P8). Os padrões são os valores medidos acima.
2. O lançador lê e valida o arquivo em `crates/launcher/src/host_tuning.rs`: chave ausente, de tipo errado ou desconhecida e valor fora da faixa recusam a carga, e o erro cita a chave.
3. Esta mudança só acrescenta o arquivo, o leitor e os testes. Os consumidores (prioridade dos executores, limite de memória e de executores pesados, variável `CARGO_BUILD_JOBS`, registro de cota, tempo máximo da classe gratuita, conferência de disco e de caminhos longos) entram em mudanças seguintes, cada uma com a sua medição.

## Alternativas

- **Valores fixos no código.** Contraria a P8 e impede ajustar por máquina.
- **Pôr as chaves em `defaults/launcher.toml`.** Mistura a supervisão do daemon com política de recursos do host; um arquivo por assunto mantém a coesão (P1).
- **Ligar o Dev Drive e o sccache por padrão.** Sem ganho medido; ficam desligados até haver medição.

## Reversão

Remover o arquivo, o módulo e este ADR; nada depende deles. Para medir de novo: prioridade e uso por núcleo (`Get-Process`, contadores de desempenho por processador lógico), memória livre durante a execução e percentual de cota no início e no fim de cada execução; repetir após a ligação dos consumidores.
