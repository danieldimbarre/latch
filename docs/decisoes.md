# Decisões medidas

Cada escolha abaixo foi testada em código nativo na mesma máquina: Ryzen 5 PRO 4650G, 16 GB de RAM, Arc B580 (driver 32.0.101.9175), Windows 11 26200, monitor de 2560×1440 a 60 Hz. Os números valem para ela. Outra placa ou outro driver pode mudar o resultado, então repita o teste antes de reaproveitar uma conclusão.

O FFmpeg só aparece nas medições, para decodificar os clipes e calcular o VMAF. Ele não faz parte do Latch.

CPU em "Mc/s" são milhões de ciclos por segundo, contados pelo Windows. O tempo de CPU comum anda em passos de 15,6 ms e oscila demais para diferenças deste tamanho.

## Onde o tempo de CPU vai

Um trace de 8 s do Latch gravando, separado por módulo:

| Parte | Amostras |
|---|---|
| Driver da Intel e runtime do oneVPL | mais da metade |
| Kernel do Windows e pilha gráfica | cerca de 30 % |
| Threads de áudio, incluindo as do Windows | cerca de 10 % |
| Código do Latch | cerca de 1 % |

A conclusão guiou o resto: otimizar o código em Rust não muda nada. Só ajuda mandar menos quadros ao driver ou dar menos trabalho por quadro.

## Adotado

| Decisão | Medição |
|---|---|
| oneVPL em vez de Direct3D 12 Video nesta placa | Mesma imagem, um quinto da CPU |
| Desktop Duplication em vez de Windows.Graphics.Capture | Com jogo, 87 contra 115 Mc/s. Com a tela parada, a segunda faz o DWM gastar 60 % a mais. Com a placa a 100 %, a segunda entregou de 50 a 56 quadros por segundo, e a primeira de 41 a 59 |
| Mudar o instante da captura quando o Windows retém imagens | Com a placa a 100 %, a perda caiu de 21 para 8, de 7,8 para 3,9 e de 5 para 0,7 a cada 60 quadros, em três gravações. Não custa nada ao jogo, e sem perda não se ativa |
| Devolver o quadro ao Windows logo após a conversão | Segurá-lo até o quadro seguinte reduziu os quadros capturados pela metade com a GPU cheia |
| Dormir até a tela mudar e pular quadros repetidos | 31 % menos ciclos no desktop. Em jogo não muda nada, porque todo quadro é novo |
| AV1 com blocos copiados dentro do quadro (IBC) e cenário de streaming de jogo | A melhor combinação medida: VMAF 96,5 com 19,3 Mbps e 84,2 com 6,8 Mbps, em 720p60 |
| Três B-frames em pirâmide | Mesma CPU que um ou sete |
| Dois quadros em voo | Igual a quatro com a GPU cheia e 67 MB a menos. Com um só, há travadas de até 25 ms |
| Ler o áudio com um timer de 20 ms | 24 Mc/s e 49 despertares por segundo. Com eventos, 32 a 38 Mc/s e 301 despertares, porque cada fonte avisa a cada 10 ms |
| Escrever com prioridade de disco baixa até acumular 8 MB | Com outro programa lendo 3,5 GB/s sem parar, a prioridade baixa deixou passar cerca de uma escrita de 1 MB por segundo, e a normal, todas as 25 pedidas. O buffer se acumulava na memória, e o Latch chegou a 305 MB. Agora ele troca de prioridade até alcançar, e ficou em 40 MB no mesmo teste |
| Reservar o arquivo do buffer em passos | Um terço do custo de CPU por bloco na primeira volta. A velocidade é a mesma |
| Devolver a memória da inicialização após 10 s | Memória residente de 179 para 13 MB, sem contar o buffer |
| Desligar as threads internas do Direct3D | Pior quadro de 3,6 ms, contra 6 a 7 ms |
| Salvar um clipe longo de cada vez e juntar os pedidos que esperam | Oito pedidos em menos de dois minutos levaram de 67 a 144 s cada, porque dividiam o mesmo disco. Detalhes em [Salvar um clipe](#salvar-um-clipe) |
| Copiar o clipe em pedaços de 4 MB, lendo um enquanto grava o outro | De 137 para 160 a 165 MB/s no mesmo SSD SATA |

## Testado e descartado

| Ideia | Motivo |
|---|---|
| Thread dedicada para esperar o bitstream | 2 % mais ciclos. A espera já não segura a captura |
| `TargetUsage` 1 ou 7 em vez de 4 | Mesma CPU, dentro de 3 % |
| Enviar quadros em lotes de 4 ou 8 | Nenhum ganho com 4. Com 8, mais CPU e quadros atrasados |
| GOP de 3 a 6 s em vez de 2 s | No máximo 1,5 % de tamanho, com 0,06 a 0,14 a menos de VMAF. O clipe perderia precisão no corte |
| `StrictGOP` | Bytes idênticos |
| Prioridade de GPU menor para a captura (-2 e -7) | Mesmo FPS no jogo e mesmos quadros capturados com a placa a 100 % |
| Pedir o quadro em fatias de 1 ou 4 ms, ou com prioridade de GPU 7 | Com a placa a 100 %, a mesma perda que uma espera única. As imagens não chegam à captura, por mais que se pergunte |
| Manter o compositor do Windows acordado (`DwmFlush`, relógio do compositor, `DCompositionBoostCompositorClock`) | Mesma perda de quadros com a placa a 100 % |
| Prender a captura à atualização do monitor | O melhor instante muda de uma gravação para outra, então uma fase fixa não serve |
| Aceitar também RGBA na Desktop Duplication | Com um jogo que desenha em RGBA, o Windows entregou BGRA nos dois casos, com o mesmo FPS e os mesmos quadros |
| Escrever o buffer sempre com prioridade de disco normal | Não é preciso. Basta mudar para a normal quando há atraso, e o jogo continua na frente no resto do tempo |
| Prealocar o arquivo inteiro do buffer | Mesma velocidade que reservar em passos, ocupando o espaço desde o início |
| Copiar o clipe em pedaços de 32 MB | Entre empate e 5 % mais rápido que 4 MB. Outro programa que lê do mesmo disco espera até 92 ms, contra 28 ms, e o clipe usa 64 MB de memória, contra 8 MB |
| Deixar o buffer em um disco diferente do disco dos clipes | Salvar fica mais rápido (5,8 s para 2.200 MB, de um NVMe para o SATA), mas o disco rápido costuma ser o do jogo, e o buffer grava nele o tempo todo. O padrão é o disco dos clipes |
| Transformar o arquivo do buffer no próprio clipe, sem copiar | O buffer dá a volta, então o fim do vídeo fica antes do começo no arquivo. O leitor de MP4 do Windows não entregou nenhum quadro de um arquivo assim, ou travou. Pelo código-fonte, o Chromium descarta o áudio depois do salto |
| O mesmo, com uma lista de edição que põe as partes em ordem | O leitor do Windows tocou 40 s de um vídeo de 20 s |
| O mesmo, com um arquivo que só cresce e solta o começo | O clipe teria o tamanho aparente de toda a sessão, e copiar ou enviar mandaria os zeros junto |
| Clonar blocos entre arquivos | Só existe em ReFS, não em NTFS |
| `target-cpu=native` | Só afeta o 1 % que é código do Latch e impediria o programa de rodar em outros PCs |
| Ajustes extras de QP por tipo de quadro | Pior qualidade pelo mesmo tamanho |
| QVBR, LA_ICQ, ROI, dirty rects, `SkipFrame` e HyperEncode em AV1 | O driver recusa ou ignora. Vale repetir após uma atualização |

O flag `SINGLETHREADED` do Direct3D também não serve: o oneVPL recusa um dispositivo sem a proteção multithread (erro -16).

## Caminho do Windows (Media Foundation)

Medido em 1440p60 com quadros sintéticos que pesam como os de um jogo, na Arc B580. O codificador é o mesmo chip do oneVPL, só muda o caminho até ele.

| Codec | Velocidade direta | Velocidade pelo Windows | Tamanho por quadro, direto | Tamanho por quadro, pelo Windows |
|---|---|---|---|---|
| AV1 | 357 fps | 380 fps | 33 KB | 72 KB |
| HEVC | 375 fps | 380 fps | 36 KB | 61 KB |
| H.264 | 340 fps | 204 fps | 42 KB | 54 KB |

- **O caminho direto vem primeiro.** Com o mesmo quantizador, o do Windows gera arquivos de 1,3 a 2,2 vezes maiores. A qualidade dos dois não foi comparada.
- **AV1 sem B-frames neste caminho.** Com três, a velocidade cai para 34 fps nesta placa, e a gravação não acompanha 60 fps. Mudar o preset de velocidade não ajudou. Pelo oneVPL os B-frames não custam nada.
- **A escala do quantizador muda com o driver.** O AV1 vai de 0 a 255, mas o codificador que a Intel registra no Windows usa de 1 a 63. O Latch pergunta a faixa e converte.
- **O quantizador vai em duas propriedades.** `AVEncVideoEncodeQP` tem um valor padrão antes dos valores de cada tipo de quadro, e `AVEncVideoEncodeFrameTypeQP` não tem. O driver da Intel usa só o valor padrão em HEVC e H.264, e em AV1 recusa a primeira. O Latch preenche as duas. Se nenhuma for aceita, resta a escala de qualidade, que não equivale ao quantizador: em AV1 ela deu 9 KB por quadro em vez de 60 a 73 KB.
- **A velocidade oscila.** No mesmo dia e com o mesmo programa, o AV1 direto ficou entre 173 e 359 fps, e pelo Windows, entre 107 e 383. A tabela mostra o que a placa alcança livre. Diferenças menores que isso não dizem nada.

## NVIDIA (NVENC)

Nada aqui foi medido, porque a máquina de desenvolvimento não tem uma placa NVIDIA. As escolhas seguem a documentação da NVIDIA:

- Quantizador constante, preset P4 e ajuste para alta qualidade.
- Três B-frames com o do meio como referência, se a placa aceitar.
- Sem duas passadas, look-ahead, AQ ou predição ponderada. Esses recursos usam os núcleos CUDA, que são do jogo.
- Três superfícies de folga além dos B-frames, o mínimo que a NVIDIA pede.
- Quando o codificador responde que está ocupado, o Latch busca o que já ficou pronto e tenta de novo, por até 5 s.
- As placas GeForce limitam as gravações simultâneas. Se o limite for atingido, a mensagem de erro diz isso.
- O quantizador dos B-frames é um chute (6/5 do normal em AV1, +2 nos outros) e precisa de um teste de qualidade.

## Prova de 20 minutos

Uma gravação de 20 minutos em modo misto com só 64 MB de memória para o buffer, com um sinal sonoro e visual sincronizado:

| | |
|---|---|
| CPU | 5,2 a 5,6 % de um núcleo do começo ao fim |
| Memória | Sem crescimento |
| Clipe de 1.264 MB | Salvo em 1,8 s |
| Duração do vídeo | 1.201,15 s |
| Diferença entre som e imagem | 34,0 ms no começo, 33,7 ms no fim |

## Salvar um clipe

Um replay de 20 minutos tem uns 2,2 GB, e salvar é copiar isso. O limite é o disco. Medido com o buffer e os clipes no mesmo SSD SATA de entrada (WD Green de 240 GB):

| | Antes | Agora |
|---|---|---|
| 2.200 MB, um pedido | 16,5 a 17,6 s em uso real | 15,8 s |
| 700 MB, só a cópia, rodadas alternadas | 6,0 a 6,7 s | 3,9 a 4,4 s |
| 700 MB, quatro pedidos em 3 s: primeiro clipe pronto | 15,1 s | 6,0 s |
| 700 MB, quatro pedidos em 3 s: tudo pronto | 19,0 s | 10,4 s |
| 700 MB, quatro pedidos em 3 s: arquivos | 4 | 2 |

- **Juntar não perde nada.** Um pedido em espera só dá lugar a outro mais novo se um clipe anterior já mostra o trecho que sobraria. Jogo, pasta e duração também precisam ser iguais. Senão, cada um vira um arquivo.
- **O pedido mais antigo da fila espera o clipe atual terminar.** Se a gravação falhar, ele ainda tem o trecho e é gravado em seguida.
- **Clipes de até 256 MB têm uma fila própria.** Eles não esperam os longos.
- **Os números oscilam.** Os pedidos seguidos têm uma medição de cada. Depois de alguns gigabytes seguidos, este SSD grava bem mais devagar: um segundo clipe de 2.200 MB, logo atrás do primeiro, levou 23 s.

## Impacto no jogo

Um jogo sintético que ocupa a GPU inteira, com o Latch gravando em 1440p60:

| | Sem o Latch | Com o Latch |
|---|---|---|
| FPS médio | 190,9 | 189,0 |
| Quadro mais lento em 99 % | 6,12 ms | 6,32 ms |
| Quadro mais lento em 99,9 % | 6,39 ms | 6,79 ms |

### Cena pesada

O gravador inteiro na qualidade máxima, em modo misto com 64 MB de memória, ao lado de um jogo sintético a 450 qps que quase não comprime (177 Mbps):

| | |
|---|---|
| FPS do jogo | 462 sem o Latch, 448 com ele |
| CPU | 12 % de um núcleo |
| Clipe de 30 s e 663 MB | Salvo em 0,9 s |
| Quadros gravados | 95 % dos 60 por segundo |

O codificador e o disco acompanharam sem atraso. Os quadros que faltam são imagens que o Windows não entregou à captura enquanto a placa estava saturada.

## Limites conhecidos

- Com a GPU a 100 %, a Desktop Duplication pode reter imagens por duas ou três atualizações do monitor. Em parte das gravações quase nada se perde. Em outras a perda chega a 40 % dos quadros nos piores instantes, e o ajuste automático a reduz para 1 a 13 %. A causa não é conhecida. Os testes foram feitos com o OBS aberto, que pode influenciar. Na tela do jogo nada se perde. Limitar o FPS do jogo evita isso: com a placa a 60 %, faltou no máximo 1 quadro em 360.
- O teste do PC repete a perda do jogo com cerca de 1 ponto percentual de variação. Por isso a janela só mostra valores inteiros.
- O bitrate não tem teto. A qualidade é fixa e o tamanho varia com a cena. O limite do buffer em megabytes evita surpresas, encurtando o replay.
- Pular quadros gera um arquivo de taxa variável. Alguns editores não lidam bem com isso, e a opção pode ser desligada.
- A exclusão de um aplicativo na faixa do desktop cobre o processo e os filhos diretos, não os netos.
- Em notebooks com duas placas, o Windows só entrega a tela à placa em que o monitor está ligado. Se ele abrir o Latch na outra, a janela explica qual ajuste do Windows resolve.

## Falta testar em outro hardware

A máquina de desenvolvimento tem uma placa Intel. O que segue depende de outra placa ou de outro monitor:

- NVIDIA e AMD em geral: velocidade, perda no jogo e qualidade. `latch-bench` mostra as duas primeiras em cerca de um minuto.
- Preset P3 e padrões de quantizador no NVENC.
- AMF, o caminho direto da AMD. Hoje essas placas usam o do Windows.
- AV1 em 1080p na série RX 7000, que codifica 1082 linhas e depende do player para cortar as que sobram.
- HDR. O Windows entrega a imagem já convertida para SDR, e a conversão dele não foi avaliada.
