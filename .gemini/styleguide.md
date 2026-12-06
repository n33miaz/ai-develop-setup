# Guia de revisão

As regras do projeto estão no `AGENTS.md` (princípios P1 a P8 e regras de segurança) e no `CONTRIBUTING.md` (branches, commits, testes e texto público). Este guia só define as prioridades da revisão.

## Prioridades

1. Perda de dados: tudo que possa apagar, mover ou sobrescrever arquivo do usuário sem decisão da trava de ações.
2. Segurança: segredo, credencial e dado pessoal não chegam a log, mensagem de erro, ambiente de processo filho nem texto público.
3. Correção de bug vem com teste de regressão que falha sem a correção.
4. Escolha com mais de uma opção razoável vira parâmetro com padrão (P8).

## Áreas sensíveis

- `crates/core/src/gate/**`: decide o que pode apagar, mover ou sobrescrever arquivos. Aponte caminho que possa sair do workspace e correção de bug sem teste de regressão.
- `crates/adapters/fs/**`: executa só o que a trava liberou. Aponte exclusão ou movimentação sem decisão da trava.
- `crates/storage/**`: campos sensíveis cifrados por coluna e usuários isolados. Aponte segredo em texto puro, log de dado sensível e leitura entre usuários.
- `crates/daemon/**`: roda como usuário comum, autentica a API local e nunca coleta nem repassa credenciais das CLIs de IA. Aponte vazamento para o ambiente de processos filhos.
- `crates/shell/**`: a ponte só envia o token depois da prova do daemon. Aponte qualquer ampliação do que chega à janela por IPC.
- `contracts/schemas/**`: os tipos gerados em Rust e TypeScript vêm destes schemas; código gerado nunca é editado à mão.
- `**/*.md`: texto público descreve o assunto e o resultado, sem histórico de processo interno, códigos de planejamento, dados pessoais nem caminhos da máquina local.

## Comentários

Aponte defeitos com um cenário concreto de falha (entrada, estado, resultado errado). Não repita preferências de formatação e lint que o rustfmt, o clippy e o CI já cobram.
