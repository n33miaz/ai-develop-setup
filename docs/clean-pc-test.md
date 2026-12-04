# Teste de instalação em um PC limpo

Este roteiro descreve o ensaio manual em Windows Sandbox. A consulta de prontidão já pode ser exercitada com os binários do desktop. O ensaio completo depende da publicação do pacote instalável, do manifesto assinado e do desinstalador.

## Pré-requisitos

- Windows 10/11 x64 com Windows Sandbox habilitado.
- Pacote de instalação e manifesto assinado obtidos previamente por um canal confiável, além da chave pública de verificação publicada pelo projeto.
- Pasta `C:\clean-pc-test\input` no computador hospedeiro contendo somente esses arquivos. O Sandbox a monta em `C:\clean-pc-test\input`, somente para leitura; a rede fica desligada.
- Use os caminhos de instalação e os comandos de verificação e remoção documentados para a versão testada.

Não coloque credenciais, dados pessoais nem arquivos que não devam ser expostos ao ambiente de teste na pasta mapeada. O Sandbox é descartável, mas o compartilhamento permite que o convidado leia todo o conteúdo dessa pasta.

## Abrir o ambiente

1. Confirme no host que a pasta de entrada contém apenas o pacote e o manifesto da mesma versão e que ambos foram obtidos por canal confiável.
2. Abra `tools/sandbox/clean-pc-install.wsb` com duplo clique. O Windows Sandbox deve iniciar sem conectividade de rede e com a pasta de entrada montada como somente leitura.
3. No convidado, confira que os arquivos esperados estão em `C:\clean-pc-test\input`. Não baixe arquivos nem habilite rede.

## Instalar

1. Use o comando de verificação de assinatura documentado para a versão para validar o manifesto e o SHA-256 de cada arquivo do pacote. Interrompa o teste se a assinatura ou qualquer hash falhar.
2. Execute o instalador oficial validado no passo anterior, sem elevação administrativa, seguindo as opções padrão documentadas.
3. Confirme que a instalação foi feita somente para o usuário do Sandbox, que o atalho esperado apareceu no menu Iniciar e que o lançador iniciou o aplicativo.
4. Registre a versão e o resultado observado sem copiar tokens, credenciais ou conteúdo privado para o relatório.

## Iniciar e consultar a saúde do daemon

Na pasta dos binários instalados, execute como usuário comum:

```powershell
.\ads-launcher.exe --check-ready 60
$LASTEXITCODE
```

O smoke usa esse comando para a partida de teste. Ele exige o modo desktop e a instalação livre para iniciar o lançador. Se o instalador já iniciou o aplicativo no Sandbox, conclua o teste do atalho e pare o lançador pelo [sinal de parada](../crates/launcher/README.md) antes da partida de teste. Para reproduzir uma instalação com configuração própria, acrescente `--config <arquivo.toml>`.

O argumento é o prazo total de prontidão em segundos inteiros positivos. O smoke usa 60 s, incluindo a espera pelo host, pelo daemon e pelo pipe de inicialização. A casca roda sem janela, confere a prova do daemon, autentica com `auth.hello` e espera um `Pong` em resposta ao `Ping` vazio na mesma conexão WebSocket de loopback. A troca de rede tem ainda o limite de 5 s da ponte desktop.

| Código | Resultado |
|---|---|
| `0` | O daemon aceitou a sessão autenticada e respondeu dentro do prazo. |
| `1` | A prontidão não foi confirmada. Inclui falha de partida, instalação em uso, recusa de autenticação, queda da conexão e prazo esgotado. |

Ao sair, o lançador encerra os processos que iniciou para a consulta. O relatório precisa apenas do código e do tempo decorrido.

Um runner que já iniciou `ads-daemon --desktop` e controla o pipe de inicialização também pode ligá-lo diretamente à entrada de `ads-shell --check-ready` e aguardar o mesmo código de saída. Nesse caso, o runner aplica seu prazo desde a partida, inclusive à espera de dados no pipe. Conecte os descritores diretamente entre os processos para manter o token fora dos argumentos, de arquivos e do console.

## Desinstalar e conferir

1. Feche o aplicativo pelo método documentado e execute o desinstalador oficial do produto, sem elevação administrativa.
2. Confirme que o atalho e os arquivos exclusivos do produto foram removidos conforme a especificação da versão.
3. Confirme que pastas compartilhadas, documentos do usuário e dados das ferramentas externas não foram alterados. Não remova manualmente itens cuja propriedade não esteja claramente identificada como pertencente ao produto.
4. Feche o Windows Sandbox para descartar o ambiente de teste. O conteúdo da pasta de entrada no host permanece intacto.

## Resultado

Registre versão do pacote, sucesso ou falha da verificação de assinatura, resultado da instalação, disponibilidade da consulta suportada de saúde, resultado da desinstalação e qualquer arquivo inesperado remanescente no Sandbox. Não inclua segredos, tokens ou dados pessoais.
