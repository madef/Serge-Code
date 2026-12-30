# Commandes de Serge Code

Deux sortes de commandes : celles du programme, tapées dans un terminal
(`serge-code …`), et celles de la console, tapées dans Serge Code lui-même
(`/…`). Cette page les liste toutes, avec ce qu'elles attendent.

*English version: [commands.md](commands.md).*

## Commandes du programme

Entre crochets : facultatif. En majuscules : une valeur à donner.

| Commande | Arguments et options | Ce qu'elle fait |
| --- | --- | --- |
| `serge-code` | `[--plan]` | Ouvre la console dans le dossier courant. Démarre le service s'il ne tourne pas. `--plan` : la session démarre en mode plan |
| `serge-code run DEMANDE…` | `[--cwd DOSSIER]` `[--plan]` `[--json]` | Envoie une demande, affiche la réponse et s'arrête. Code de sortie 0 si le travail a abouti. `--cwd` : dossier de travail (par défaut le dossier courant). `--json` : sort les événements en JSON, un par ligne, pour un script. `@chemin` dans la demande joint un fichier |
| `serge-code sessions` | | Liste les sessions |
| `serge-code status` | | État du service : version, modèle, dossiers autorisés, adresse du site de suivi |
| `serge-code stop` | | Arrête le service |
| `serge-code daemon` | | Lance le service au premier plan. Inutile en temps normal : il démarre tout seul |
| `serge-code service install` | | Installe le service permanent : il démarre avec la machine et redémarre s'il s'arrête |
| `serge-code service restart` | | Redémarre le service, par exemple après une mise à jour du programme |
| `serge-code service uninstall` | | Retire le service permanent |
| `serge-code folder add [CHEMIN]` | | Autorise un dossier et ses sous-dossiers (par défaut le dossier courant) |
| `serge-code folder list` | | Liste les dossiers autorisés |
| `serge-code site` | `[--bind IP]` `[--port N]` `[--public-url ADRESSE]` | Sans option : où est le site de suivi. `--bind` : `127.0.0.1` par défaut (cette machine seulement), `0.0.0.0` pour tous ses réseaux. `--port` : 4781 par défaut. `--public-url` : l'adresse sous laquelle un tunnel ou un proxy le publie ; `""` l'oublie. Voir « Publier le site de suivi » |
| `serge-code provider add` | | Ajoute un fournisseur de modèles. Pose les questions une à une : d'où vient la clé, le nom, la clé (saisie masquée), puis les modèles à garder |
| `serge-code provider list` | | Liste les fournisseurs et dit si chacun a sa clé |
| `serge-code provider remove NOM` | | Retire un fournisseur |
| `serge-code remote` | | État de l'accès distant : port, empreinte de cet hôte, appareils associés |
| `serge-code remote open` | `[--bind IP]` `[--port N]` `[--address ADRESSE]` | Ouvre le port de l'accès distant. `--bind` : l'adresse IP d'écoute, `127.0.0.1` par défaut (cette machine seulement), `0.0.0.0` pour tous ses réseaux. `--port` : 4780 par défaut. `--address` : l'adresse à donner aux appareils quand un tunnel ou un proxy est placé devant, par exemple `wss://code.example.org` ; `""` l'oublie. Les trois sont retenues, et le port peut être déplacé sans couper les appareils connectés |
| `serge-code remote close` | | Ferme le port et coupe toutes les connexions distantes |
| `serge-code remote pair [NOM]` | | Ouvre le port si besoin et affiche un jeton d'association, valable 10 minutes, pour un seul appareil, avec l'adresse à saisir sur l'appareil et l'empreinte de cet hôte. `NOM` : nom donné d'avance à l'appareil |
| `serge-code remote revoke APPAREIL` | | Oublie un appareil, par son nom ou son empreinte, et coupe ses connexions |
| `serge-code connect ADRESSE` | `[--token JETON]` `[--name NOM]` `[--plan]` | Ouvre la console sur un Serge Code distant. `ADRESSE` : `hôte:port`, ou l'adresse `https://` d'un tunnel. `--token` : le jeton, la première fois seulement. `--name` : nom de cet appareil chez l'hôte (par défaut le nom de la machine) |
| `serge-code --version` | | Version du programme |
| `serge-code COMMANDE --help` | | Aide d'une commande |

La variable d'environnement `SERGE_CODE_HOME=DOSSIER` range la configuration,
les données et le service dans ce dossier : c'est ainsi qu'on fait tourner une
deuxième instance, séparée, sur la même machine.

## Commandes de la console

Elles se tapent à la place d'un message. Les noms français et anglais
marchent tous les deux.

### Sessions

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/new` | | La prochaine demande ouvre une nouvelle session |
| `/sessions` | | Liste les sessions, numérotées |
| `/load N` | numéro de `/sessions`, ou identifiant | Ouvre cette session dans cet écran et réaffiche son histoire |
| `/remove` | | Supprime la session courante |
| `/projets` (`/projects`) | | Liste les dépôts Git des dossiers autorisés, numérotés |
| `/cd CHEMIN` ou `/cd N` | un chemin, ou un numéro de `/projets` | Change le dossier où la prochaine session travaillera |
| `/dossiers` (`/folders`) | | Liste les dossiers autorisés |
| `/autoriser [CHEMIN]` (`/authorize`) | un chemin ; par défaut le dossier courant | Autorise un dossier et ses sous-dossiers |

### Travail

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/go` | | Lance le travail sur les messages en attente |
| `/retire N` (`/unqueue N`) | numéro du message en attente | Retire ce message de la file |
| `/stop` | | Interrompt le travail en cours |
| `/mode [plan\|auto]` | sans argument : bascule | `plan` : le modèle lit et propose, sans rien écrire ni lancer. `auto` : il travaille librement dans les dossiers autorisés. Choisir `plan` pendant un travail arrête tout de suite les écritures et les commandes |
| `/cout` (`/cost`) | | Coût de la session, en dollars et en jetons |

### Git

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/diff` | | Affiche les changements du dossier de la session |
| `/worktree` | | Passe la session dans un worktree à elle, sur sa propre branche. Avant le premier message : la session qui commence y travaillera dès le départ |
| `/commit [PRÉCISION]` | texte libre, facultatif | Fait préparer et faire un commit (c'est un skill) |
| `/mr [PRÉCISION]` | texte libre, facultatif | Fait ouvrir une demande de fusion, GitHub ou GitLab (c'est un skill) |

### Skills

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/skills` | | Liste les skills disponibles |
| `/NOM-DU-SKILL [PRÉCISION]` | texte libre, facultatif | Lance ce skill, par exemple `/review-diff` ou `/write-tests le module panier` |

### Modèles et fournisseurs

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/fournisseur` (`/providers`) | | Liste les fournisseurs |
| `/fournisseur retirer NOM` | nom du fournisseur | Retire un fournisseur. L'ajout se fait par `serge-code provider add`, pour que la clé soit saisie masquée |
| `/modeles NOM` (`/models NOM`) | nom du fournisseur | Liste les modèles que ce fournisseur propose, numérotés, avec prix et contexte quand ils sont connus |
| `/modeles NOM 1,3,5` ou `/modeles NOM tout` | numéros de la liste | Choisit les modèles gardés pour ce fournisseur |
| `/model` | | Montre le modèle et l'effort de chaque rôle pour la session, et dit quand un choix vient de la session ou du projet |
| `/model RÔLE fournisseur/modèle [EFFORT]` | rôle : `lead`, `developer`, `reviewer`, `integrator`, `summary`, `solo` | Change le modèle d'un rôle **pour cette session**, et son effort si on le donne. Avant le premier message, le choix vaut pour la session qui va commencer |
| `/model RÔLE EFFORT` | par exemple `/model lead high` | Change seulement l'effort d'un rôle, pour cette session |
| `/model … --projet` | à ajouter à l'une des deux formes ci-dessus | Enregistre le choix pour le projet, dans `.serge-code/project.toml` : il vaut pour toutes ses sessions |
| `/model … --global` | à ajouter à l'une des deux formes ci-dessus | Enregistre le choix dans la configuration générale |

Trois niveaux décident du modèle d'un rôle, le plus précis l'emporte : la
session, puis le projet, puis la configuration générale.

### Site de suivi

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/site [--bind IP] [--port N] [--public-url ADRESSE]` | comme `serge-code site` | Sans option : où est le site de suivi ; avec : le déplace ou le publie |
| `/captures` | | Prend maintenant des captures des pages du projet, visibles sur le site |

### Accès distant

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/remote` | | État de l'accès distant |
| `/remote open [--bind IP] [--port N] [--address ADRESSE]` | comme `serge-code remote open` | Ouvre le port, ou le déplace |
| `/remote close` | | Ferme le port |
| `/remote pair [NOM]` | nom donné d'avance à l'appareil, facultatif | Affiche un jeton d'association |
| `/remote revoke NOM` | nom ou empreinte de l'appareil | Oublie un appareil |
| `/connect ADRESSE [JETON]` | adresse de l'hôte ; le jeton la première fois | Relie cet écran à un Serge Code distant |

### Divers

| Commande | Ce qu'elle fait |
| --- | --- |
| `/aide` (`/help`) | Liste des commandes |
| `/quit` | Quitte l'écran ; le service continue |

## Dans un message

| Écriture | Effet |
| --- | --- |
| `@chemin/vers/fichier` | Joint ce fichier au message : image, PDF, texte ou autre. Le fichier est lu sur la machine où l'on tape |
| `o` ou `n`, seul sur la ligne | Répond à une demande d'autorisation d'écrire dans un nouveau dossier |
| une réponse, ou le numéro d'une proposition | Répond à une question posée par le modèle |

## Touches

| Touche | Effet |
| --- | --- |
| Entrée | Envoie le message. Selon le réglage `[console] send`, cela lance le travail (`direct`) ou met seulement le message en attente (`queue`, puis `/go`) |
| Ctrl-C | Interrompt le travail en cours |
| Ctrl-D | Quitte l'écran |

## Réglages

Les réglages sont dans `~/.config/serge-code/config.toml`, et ce qu'un projet
déclare dans `.serge-code/project.toml` à sa racine. Les deux sont décrits
dans le [README](../README.md#configuration).

## La touche Tab

Dans la console, Tab complète une commande (`/rem` puis Tab propose `/remove`
et `/remote`), puis ce qu'elle accepte : `/remote ` puis Tab liste `open`,
`close`, `pair`, `revoke`, `status` ; `/remote open --` liste ses options.
Les skills se complètent comme les commandes. Après `/remote` et `/site`,
l'écran rappelle ce qu'on peut taper ensuite.

## Ouvrir l'accès distant, pas à pas

Par défaut, le port n'écoute que sur la machine elle-même : rien n'est exposé
tant que vous ne l'avez pas demandé. Il y a deux façons de le rendre joignable.

**Sur le même réseau** (ou un réseau privé comme un VPN) :

```
serge-code remote open --bind 0.0.0.0
serge-code remote pair telephone
```

La seconde commande affiche le jeton et les adresses de la machine
(`192.168.1.27:4780`, par exemple) : c'est ce qu'on saisit sur l'appareil.

**Depuis Internet, par un tunnel ou un proxy** (Cloudflare Tunnel, nginx,
Caddy…) : faites pointer un nom public vers le port de Serge Code, en HTTP,
WebSocket autorisé, puis notez ce nom :

```
serge-code remote open --bind 0.0.0.0 --address wss://code.example.org
serge-code remote pair telephone
```

`--bind 127.0.0.1` suffit si le tunnel tourne sur la machine elle-même, hors
conteneur. Serge Code ne configure pas le tunnel et ne dépend d'aucun : il
chiffre lui-même la conversation de bout en bout, le tunnel ne transporte que
des octets illisibles. N'ajoutez pas de page de connexion devant ce nom : un
client qui n'est pas un navigateur ne peut pas la passer, et la protection est
déjà là (seuls les appareils associés et le porteur d'un jeton valide sont
écoutés).

Ensuite : `serge-code remote` liste les appareils et montre qui est connecté,
`serge-code remote revoke NOM` en oublie un, `serge-code remote close` ferme
tout. Un appareil retient un hôte par son adresse : si l'adresse change, il
s'associe de nouveau avec un nouveau jeton.

## Publier le site de suivi

Le site montre les avant-après, les documents et les maquettes des projets,
jamais une conversation. Il n'a **aucun mot de passe** et n'écoute par défaut
que sur la machine elle-même.

```
serge-code site
serge-code site --bind 0.0.0.0 --public-url https://suivi.example.org
```

La première commande dit où il est. La seconde le fait écouter sur les
réseaux de la machine et note l'adresse sous laquelle un tunnel ou un proxy le
publie : c'est celle que reçoivent les écrans distants. Le protéger est à
votre charge : placez devant ce nom la page de connexion de votre tunnel ou de
votre proxy. Le site ne répond que s'il est demandé par une adresse IP, par
`localhost` ou par le nom donné à `--public-url` ; sous un autre nom, il
répond 403.
