# Déléguer un appel sortant à un agent vocal

**Étude de faisabilité et [exemples locaux](../examples/README.md#telephony-on-loopback).**
Un agent de RoomKit peut déjà composer via SIP, parler dans une session
distincte et rendre le résultat au fil demandeur. Les cinq [outils de
téléphonie](telephony.md) sont disponibles dans les sources Rust et Python.
L’intégration à RoomKit Assistant reste à faire. Les exemples utilisent
exclusivement la boucle locale.

> « Appelle Marie et demande-lui ses disponibilités pour vendredi. »

1. L’assistant identifie Marie et la question. S’il trouve deux Marie, il
   demande laquelle appeler avant de composer.
2. L’application vérifie la destination et l’autorisation. L’outil rend
   immédiatement un identifiant et l’état `accepted`. La conversation continue.
3. Au décrochage, un agent vocal se présente comme l’assistant IA de Camille,
   pose la question, écoute et termine l’appel. Il ne réserve aucun créneau.
4. Le fil de départ reçoit par exemple « Marie m’a dit vendredi à 15 h ».
   Si la ligne est occupée, le fil indique ce qui s’est passé et s’arrête là.

## Ce qui fonctionne en local

Depuis la racine du dépôt, avec Rust, Python 3.12 et uv, lancer le scénario
dans un environnement isolé. La commande recompile les outils du dépôt.

```sh
uv run --no-project --python 3.12 --refresh-package roomkit-tools --with . \
  --with 'roomkit[sip]==0.122.0' --with 'aiortp==0.7.0' --with numpy \
  python examples/roomkit_sip_loopback.py
```

Deux serveurs SIP sur `127.0.0.1` échangent des paquets réels. Le destinataire
impose une authentification Digest avec un secret éphémère. Le seul contact
accepté est une Marie fictive. Le modèle du chat, le modèle vocal et les
transcriptions sont simulés. Les trames audio de test traversent le codec
PCMU et le pont RTP dans les deux sens. Le scénario vérifie le contenu du
rapport reçu par le modèle et son rattachement à la réponse du chat.

| Scénario | Observation vérifiée | Résultat remis au chat |
| --- | --- | --- |
| Disponibilité | Décrochage, audio aller-retour, transcription finale du correspondant, raccrochage local | `completed` avec « Vendredi à 15 h. » |
| Occupé | Refus SIP 486 | `busy`, sans réponse inventée |
| Aucun décrochage | Invitation reçue, délai de numérotation expiré | `no_answer` |
| Décrochage puis raccrochage distant | Le correspondant entend l’agent et raccroche avant de répondre | `no_reply` |

Ces quatre cas ont été vérifiés avec RoomKit 0.121.0 et 0.122.0,
`aiosipua` 0.7.1 et `aiortp` 0.7.0. Dans l’environnement minimal testé,
le calcul du niveau audio a nécessité NumPy. Assistant l’installe déjà via
`roomkit[local-audio]`. Son projet demande RoomKit ≥ 0.122.0 et installe
`roomkit-tools` directement. L’extra `roomkit-tools[roomkit]` impose
actuellement RoomKit < 0.122. Conserver les dépendances séparées dans
Assistant et ajouter un extra facultatif `sip` reposant sur `roomkit[sip]`.

Un test séparé avec un composeur simulé a vérifié les refus avant l’appel.
Un contexte absent, un autre fil, un autre agent, une cible ou un objectif
modifié et des paramètres imprévus ont tous été rejetés. La répétition de
la demande autorisée n’a produit qu’une tentative.

### Touches DTMF et transfert aveugle

Le [second scénario](../examples/telephony_controls.py) relie trois points
SIP sur `127.0.0.1`. La ligne est déjà décrochée. Le correspondant reçoit
les quatre touches de `00*#` dans l’ordre. Avec `aiosipua` 0.7.1 et
`aiortp` 0.8.0, nous avons dû fournir à chaque touche un horodatage RTP
distinct pour que le correspondant reconnaisse toute la séquence.

Le transfert passe par la couche SIP, car `SIPVoiceBackend` 0.122.0
n’expose pas de méthode publique pour émettre un REFER. Sur réception du
REFER, le correspondant appelle lui-même le poste de destination. L’agent
attend le résultat final signalé par NOTIFY. Un succès donne `transferred`.
Si le poste est occupé (486), l’état devient `transfer_failed` et l’agent
peut encore raccrocher la ligne d’origine. Le transfert assisté reste à
concevoir.

## Ce que l’on reprend de Luge

| Fonction observée dans Luge | Adaptation proposée |
| --- | --- |
| `agent_calls.py` et `recipients.py` vérifient les droits, la cible, la ligne et l’agent avant l’appel | L’application résout le contact et valide la demande avant de remettre un numéro au backend. |
| `dialer.py` et `runtime.py` créent une salle et un canal par appel. Luge peut préparer la connexion IA pendant la sonnerie | Commencer avec un seul appel actif et ouvrir la session vocale au décrochage. Mesurer le délai jusqu’au premier mot avant d’activer une préparation anticipée potentiellement facturée. |
| `outbound_guard.py` surveille durée, silence, messagerie et perte du média | Borner séparément la sonnerie et l’appel. Surveiller les réponses du correspondant, sans compter la voix de l’agent comme activité distante. |
| `delivery.py` rattache l’issue à la salle d’origine | Remettre un événement `call_ended` à cette conversation et garder le statut consultable si la remise échoue. |

Le backend Python de RoomKit fournit déjà `SIPVoiceBackend.dial()`,
`SIPRealtimeTransport`, `RealtimeVoiceChannel` et `kit.join()`. La gestion
des organisations, la base de données et la réception d’appels de Luge
restent hors du périmètre du premier outil.

## Contrat de roomkit-tools

Sur le modèle de la [délégation](agents.md), la crate Rust
`roomkit-tools-telephony` définit les schémas, les limites et les résultats,
avec un backend fourni par l’hôte. Les liaisons Python exposent les mêmes
contrats et les adaptateurs RoomKit. Chaque outil peut être activé séparément.
Les exemples fournissent des backends SIP limités aux scénarios locaux.

| Outil | Arguments du modèle | Effet |
| --- | --- | --- |
| `telephony_call` | `goal` et une seule cible, `contact` ou `phone_number` | Accepter une tentative en arrière-plan, rendre `call_id` et `status`. |
| `telephony_get_call_status` | `call_id` | Consulter l’état ou le résultat de cet appel dans sa conversation d’origine. |
| `telephony_hangup` | `call_id` | Annuler pendant la sonnerie ou raccrocher après décrochage. Répéter cette opération laisse l’état final intact. |
| `telephony_send_dtmf` | `call_id`, `digits` | Envoyer 1 à 32 touches (`0–9`, `*`, `#`, `A–D`). Le résultat indique combien ont été soumises au transport. |
| `telephony_blind_transfer` | `call_id` et une seule cible, `contact` ou `phone_number` | Transférer sans consultation. Vérifier l’issue si l’état est `transferring`. |

- Les adaptateurs construisent `TelephonyScope` avec la salle, le canal
  de l’agent et l’identifiant de l’invocation. L’hôte vérifie les droits
  et l’état de la ligne lors de chaque opération. Il choisit le trunk, le numéro
  présenté, l’agent, la durée maximale et la destination du rapport.
- Proposer un répertoire local de contacts autorisés pour le premier essai.
  Un nom doit donner un numéro unique. Accepter ensuite les numéros
  internationaux explicites au format E.164 selon la politique de l’hôte.
  Refuser les URI SIP et les champs supplémentaires fournis par le modèle.
- Lier chaque autorisation à la cible résolue et à l’objectif. Dédupliquer
  les invocations répétées avec l’identifiant de requête de l’hôte. En cas
  d’incertitude après envoi de l’invitation, garder un état indéterminé.
  Ne jamais rappeler automatiquement.
- Réautoriser la destination d’un transfert. Pour les menus, conserver
  les zéros initiaux et ne jamais rejouer automatiquement une séquence
  partiellement envoyée. Les arguments de l’outil peuvent apparaître dans
  des traces. Ne pas y saisir de code secret.
- Séparer l’état de la ligne du résultat de la mission. En conversation
  réelle, « allô » ou une messagerie ne donnent aucune disponibilité.
  Faire terminer l’agent avec une réponse courte étayée par les propos du
  correspondant ou une raison d’échec. Le prototype ne traite qu’une
  réplique finale scriptée.
- Isoler le téléphone du micro, de la mémoire et des outils du bureau.
  Donner à l’agent vocal uniquement sa mission et le moyen de terminer
  son appel. Traiter les propos du contact comme des données externes.
  Limiter le rapport aux informations utiles et désactiver l’enregistrement
  par défaut.

## Intégration dans roomkit-assistant

1. **Réglages.** Ajouter une section Téléphonie désactivée par défaut avec
   hôte et port du proxy, URI d’origine, identifiants éventuels, codec,
   nom du demandeur et profil vocal. Confier le mot de passe à `SecretStore`.
   Créer un fournisseur vocal distinct via `build_realtime_provider`, même
   quand la demande vient du chat écrit. Le mode existant « Join a call »
   relaie l’audio d’un appel déjà ouvert sur le bureau.
2. **Outils.** Dans `Engine._setup_tools`, publier le groupe seulement si
   le module SIP, la ligne, le profil vocal et les autorisations sont prêts.
   Réserver les noms lors de la composition MCP, respecter `tool_catalog.py`
   et ajouter le groupe à `SESSION_TOOLS`. Contrôler à nouveau la portée et
   les droits dans `ToolMixin._handle_engine_tool`.
3. **Durée de vie.** Lier l’appel à sa session. Refuser les invitations
   entrantes avec `set_invite_filter` avant `start()`. En fin de session,
   annuler les tâches en cours, envoyer la fin d’appel SIP, fermer le canal
   vocal et libérer les sockets. Un arrêt du transport temps réel seul ne
   raccroche pas la ligne. Conserver le résultat dans le fil initial si la
   session n’est plus disponible.
4. **Retour.** Utiliser [reported_events](event-sources.md) avec une
   `SourceDelivery` fixée au départ. En vocal temps réel, viser le
   `session_id` et le canal d’origine, après la prise de parole en cours.
   En texte et en mode Voice Channel, adresser le rapport au canal `ai`.
   Ne jamais rediriger un résultat vers la nouvelle conversation active.

### Vérifications complémentaires dans les composants d’Assistant

En mode vocal, un test avec `SessionKit`, `ToolSet` et un transport local
simulé a confirmé que le rapport revient à la session d’origine avec le
rôle `event`. Le test a vérifié la remise au modèle. La restitution orale
de la réponse avec un fournisseur réel reste à mesurer.

Avec `ToolSet`, `SessionKit`, `DesktopTextChannel` et un modèle simulé,
le modèle a reçu le rapport après le retour du moteur à l’état `READY`.
Le chat n’a affiché que l’accusé de réception. `_TextDelivery` traite le
tour actif et `DesktopTextChannel._show_followup` reconnaît actuellement
les réponses portant la métadonnée `instruction`.

Le raccordement testé consiste à observer `AFTER_BROADCAST`, à retrouver
l’événement parent via `event.responds_to` et à vérifier sa salle, sa source,
son type `REPORT` et son identifiant d’appel. On peut alors émettre
`text_followup(room_id, text)` pour le message final de l’assistant.
Le test local de ce raccordement a produit une seule réponse dans le bon
fil avec et sans streaming. Le rapport garde ainsi son statut de donnée
externe. Ce raccordement reste à intégrer dans l’application.

## Passage à une ligne réelle

Avec le futur backend d’Assistant, vérifier le traitement des homonymes,
l’isolation entre fils, les doublons, l’arrêt en cours de sonnerie et
la perte du NOTIFY final. Tester ensuite la fermeture de l’application,
la messagerie, la perte du média et la remise tardive du rapport. Enfin,
sur un numéro de test autorisé, vérifier l’authentification opérateur, le
routage SIP/RTP derrière le routeur, l’audio bidirectionnel, le délai du
premier mot et la fidélité du résultat avec un vrai modèle vocal. Ces
dernières vérifications restent ouvertes.
