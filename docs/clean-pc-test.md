# Teste de instalação em um PC limpo

Este roteiro descreve o ensaio manual em Windows Sandbox. O instalador v0.1.0 ainda não está disponível nesta branch: o ADR 0029 é uma proposta e o repositório ainda não publica pacote instalável, manifesto assinado, interface de saúde do daemon ou desinstalador. Execute os passos de instalação, saúde e remoção somente quando esses artefatos e comandos forem publicados; não substitua a verificação de assinatura por uma instalação sem validação.

## Pré-requisitos

- Windows 10/11 x64 com Windows Sandbox habilitado.
- Pacote de instalação e manifesto assinado obtidos previamente por um canal confiável, além da chave pública de verificação publicada pelo projeto.
- Pasta `C:\clean-pc-test\input` no computador hospedeiro contendo somente esses arquivos. O Sandbox a monta em `C:\clean-pc-test\input`, somente para leitura; a rede fica desligada.
- Os nomes e comandos exatos do instalador, verificador de assinatura, consulta de saúde e desinstalador devem vir das instruções da versão testada. Não os deduza pelo nome do arquivo.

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

1. Inicie o aplicativo pelo atalho criado pelo instalador e aguarde a janela terminar de carregar.
2. Use a consulta de saúde local documentada para a versão. O daemon atual expõe uma API local autenticada por WebSocket com porta efêmera, não um endpoint HTTP público de health check; não use uma requisição HTTP inventada como prova de saúde. Até que exista um comando ou procedimento de saúde suportado, registre esta etapa como bloqueada, sem tentar ler o token de execução.
3. Considere o daemon saudável somente quando o método suportado confirmar que o processo está ativo e aceita a conexão local autenticada. Registre apenas o resultado e o tempo decorrido.

## Desinstalar e conferir

1. Feche o aplicativo pelo método documentado e execute o desinstalador oficial do produto, sem elevação administrativa.
2. Confirme que o atalho e os arquivos exclusivos do produto foram removidos conforme a especificação da versão.
3. Confirme que pastas compartilhadas, documentos do usuário e dados das ferramentas externas não foram alterados. Não remova manualmente itens cuja propriedade não esteja claramente identificada como pertencente ao produto.
4. Feche o Windows Sandbox para descartar o ambiente de teste. O conteúdo da pasta de entrada no host permanece intacto.

## Resultado

Registre versão do pacote, sucesso ou falha da verificação de assinatura, resultado da instalação, disponibilidade da consulta suportada de saúde, resultado da desinstalação e qualquer arquivo inesperado remanescente no Sandbox. Não inclua segredos, tokens ou dados pessoais.
