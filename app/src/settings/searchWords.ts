import type { Language } from "../types";

/** What people call a setting when they don't know its name, in the order of WORD_LANGUAGES.
 * Keyed by the translation key of the setting's name, so the words follow it to any page. */
export const WORD_LANGUAGES = ["en", "fr", "es", "ru"] as const satisfies readonly Language[];

type Words = readonly [en: string, fr: string, es: string, ru: string];

export const SEARCH_WORDS: Record<string, Words> = {
  // Pages
  settingsGeneral: ["interface", "interface", "interfaz", "интерфейс"],
  models: ["LLM, AI model, GGUF, local models", "LLM, modèle d'IA, GGUF, modèles locaux", "LLM, modelo de IA, GGUF, modelos locales", "LLM, модель ИИ, нейросеть, локальные модели"],
  providers: ["cloud models, OpenAI, Anthropic, Claude, ChatGPT, Gemini, OpenRouter, Ollama, LM Studio, account, subscription", "modèles cloud, OpenAI, Anthropic, Claude, ChatGPT, Gemini, OpenRouter, Ollama, compte, abonnement", "modelos en la nube, OpenAI, Anthropic, Claude, ChatGPT, Gemini, OpenRouter, Ollama, cuenta, suscripción", "облачные модели, OpenAI, Anthropic, Claude, ChatGPT, Gemini, OpenRouter, Ollama, аккаунт, подписка"],
  webPage: ["internet search, browse the web", "recherche internet, navigation", "buscar en internet, navegar", "поиск в интернете, веб-поиск"],
  statistics: ["usage, costs, spending, tokens used, history", "utilisation, coûts, dépenses, tokens utilisés, consommation", "uso, costes, gasto, tokens usados, consumo", "использование, расходы, затраты, потрачено токенов"],
  memoryPage: ["remember, what it knows about me, facts", "souvenirs, retenir, ce qu'il sait de moi", "recuerdos, recordar, lo que sabe de mí", "воспоминания, запомнить, что знает обо мне"],
  data: ["storage, disk space, privacy, delete everything, telemetry, tracking, what is saved about me", "stockage, espace disque, vie privée, tout supprimer, télémétrie, suivi, ce qui est enregistré sur moi", "almacenamiento, espacio en disco, privacidad, borrar todo, telemetría, rastreo, lo que se guarda sobre mí", "хранилище, место на диске, приватность, удалить всё, телеметрия, слежка, что хранится обо мне"],
  diagnostics: ["debug, troubleshooting, crash, bug report", "débogage, dépannage, plantage, rapport de bug", "depuración, solución de problemas, fallo, informe de error", "отладка, неполадки, сбой, отчёт об ошибке"],
  extensions: ["plugins, add-ons, integrations", "plugins, modules, intégrations", "plugins, complementos, integraciones", "плагины, дополнения, интеграции"],
  remoteAccess: ["phone, mobile, smartphone, tablet, QR code", "téléphone, mobile, smartphone, tablette, code QR", "teléfono, móvil, celular, tableta, código QR", "телефон, смартфон, мобильный, планшет, QR-код"],
  apiServer: ["local server, OpenAI-compatible, endpoint, REST, developers", "serveur local, compatible OpenAI, développeurs", "servidor local, compatible con OpenAI, desarrolladores", "локальный сервер, совместимый с OpenAI, разработчикам"],
  talk: ["voice chat, speech, voice mode, conversation", "mode vocal, conversation vocale, parole", "modo de voz, conversación por voz, habla", "голосовой режим, разговор, речь"],
  library: ["documents, files, RAG, knowledge base, PDF", "documents, fichiers, RAG, base de connaissances, PDF", "documentos, archivos, RAG, base de conocimiento, PDF", "документы, файлы, RAG, база знаний, PDF"],
  projects: ["workspaces, folders, repositories", "espaces de travail, dossiers, dépôts", "espacios de trabajo, carpetas, repositorios", "рабочие папки, репозитории"],
  hooksPage: ["automation, scripts, before and after commands", "automatisation, scripts, hooks", "automatización, scripts, hooks", "автоматизация, скрипты"],
  routinesPage: ["scheduled tasks, cron, automation, recurring, timer, every day", "tâches planifiées, cron, automatisation, récurrent, tous les jours", "tareas programadas, cron, automatización, recurrente, cada día", "задачи по расписанию, cron, автоматизация, планировщик, каждый день"],
  permissions: ["approvals, ask before running, allow list, block list, safety", "approbations, demander avant d'exécuter, liste blanche, liste noire, sécurité", "aprobaciones, preguntar antes de ejecutar, lista blanca, lista negra, seguridad", "подтверждения, спрашивать перед запуском, белый список, чёрный список, безопасность"],

  // Updates
  settingsUpdates: ["check for updates, upgrade, new version, latest version", "mise à niveau, nouvelle version, vérifier les mises à jour", "nueva versión, buscar actualizaciones", "новая версия, проверить обновления, обновить"],
  updateChannel: ["release channel, stable", "canal de publication, stable", "canal de publicación, estable", "канал выпусков, стабильная версия"],
  updateFromMain: ["beta channel, nightly, dev build, preview, early access", "bêta, version de développement, préversion, accès anticipé", "beta, versión de desarrollo, versión preliminar, acceso anticipado", "бета, сборка разработчиков, ранний доступ"],
  updateAutoAtStartup: ["automatic updates, update by itself, stop updating", "mises à jour automatiques, arrêter les mises à jour", "actualizaciones automáticas, dejar de actualizar", "автоматические обновления, автообновление, отключить обновления"],
  updateVersions: ["version number, build, about, which version", "numéro de version, à propos, quelle version", "número de versión, acerca de, qué versión", "номер версии, сборка, о программе, какая версия"],
  updateLocalEngine: ["GPU, graphics card, llama.cpp, CUDA, Vulkan, Metal, NVIDIA, AMD, CPU, processor", "GPU, carte graphique, llama.cpp, CUDA, Vulkan, NVIDIA, AMD, CPU, processeur", "GPU, tarjeta gráfica, llama.cpp, CUDA, Vulkan, NVIDIA, AMD, CPU, procesador", "GPU, видеокарта, llama.cpp, CUDA, Vulkan, NVIDIA, AMD, CPU, процессор"],
  updateSandboxImage: ["VM image, Debian, sandbox version", "image de la VM, Debian", "imagen de la VM, Debian", "образ виртуальной машины, Debian"],

  // General
  appearance: ["look and feel, style, display", "style, présentation, affichage", "estilo, aspecto, pantalla", "внешний вид, стиль, экран"],
  theme: ["dark mode, light mode, night mode, dark theme, black background, match system", "mode sombre, mode clair, mode nuit, thème foncé, fond noir", "modo oscuro, modo claro, modo noche, tema negro, fondo negro", "тёмная тема, светлая тема, ночной режим, тёмный режим, чёрный фон"],
  accentColor: ["highlight color, colour, button color", "couleur des boutons, couleur principale", "color de los botones, color principal", "цвет кнопок, основной цвет"],
  textSize: ["font size, bigger text, larger, smaller, zoom, scale, readability", "taille de police, texte plus grand, agrandir, zoom, lisibilité", "tamaño de letra, tamaño de fuente, texto más grande, zoom, agrandar", "размер шрифта, крупный текст, увеличить, масштаб, буквы"],
  language: ["translation, English, French, Spanish, Russian, locale", "traduction, français, anglais, espagnol, russe, language", "traducción, español, inglés, francés, ruso, lengua", "перевод, русский, английский, французский, испанский"],
  showMetrics: ["tokens per second, performance, stats under replies, tok/s, cost per reply", "tokens par seconde, performances, statistiques sous les réponses", "tokens por segundo, rendimiento, estadísticas bajo las respuestas", "токены в секунду, производительность, статистика под ответами"],
  answerNotices: ["notifications, alerts, notify, toast, popup, answer ready, background", "notifications, alertes, prévenir, réponse prête, arrière-plan", "notificaciones, avisos, alertas, respuesta lista, segundo plano", "уведомления, оповещения, сообщить, ответ готов, в фоне"],
  defaultShell: ["terminal, PowerShell, bash, zsh, cmd, console", "terminal, PowerShell, bash, zsh, console", "terminal, PowerShell, bash, zsh, consola", "терминал, PowerShell, bash, zsh, консоль"],
  cliTool: ["CLI, draggy command, terminal command, PATH, install CLI", "CLI, commande draggy, PATH", "CLI, comando draggy, PATH", "CLI, команда draggy, PATH"],
  onbRunAgain: ["onboarding, first run, wizard, start over, welcome screen", "premier lancement, assistant de configuration, recommencer, accueil", "primer inicio, asistente de configuración, empezar de nuevo, bienvenida", "первый запуск, мастер настройки, начать сначала, приветствие"],

  // Models
  installed: ["my models, delete a model, uninstall, unload, free up space", "mes modèles, supprimer un modèle, désinstaller, libérer de l'espace", "mis modelos, borrar un modelo, desinstalar, liberar espacio", "мои модели, удалить модель, освободить место"],
  downloadModel: ["get a model, install a model, new model, Hugging Face, add model, find models, RAM, VRAM, which model fits my computer", "installer un modèle, nouveau modèle, Hugging Face, ajouter un modèle, RAM, VRAM, mémoire vive, quel modèle pour mon ordinateur", "instalar un modelo, nuevo modelo, Hugging Face, añadir modelo, bajar modelo, RAM, VRAM, memoria RAM, qué modelo cabe en mi equipo", "установить модель, новая модель, Hugging Face, добавить модель, загрузить модель, RAM, VRAM, оперативная память, какая модель подойдёт компьютеру"],
  planModel: ["planning, plan mode model", "planification, mode plan", "planificación, modo plan", "планирование, режим плана"],
  summaryModel: ["summarize, compaction model", "résumer, modèle de compactage", "resumir, modelo de compactación", "сводка, краткое содержание, модель сжатия"],
  auxModel: ["second model, helper model, small model, background model", "second modèle, petit modèle, modèle d'appoint", "segundo modelo, modelo pequeño, modelo de apoyo", "вторая модель, маленькая модель, фоновая модель"],
  embeddingModel: ["document search, vectors, RAG, semantic search", "recherche de documents, vecteurs, RAG, recherche sémantique", "búsqueda de documentos, vectores, RAG, búsqueda semántica", "поиск по документам, векторы, RAG, семантический поиск"],
  imageModel: ["picture model, draw, generate pictures, Stable Diffusion, DALL-E, art", "modèle de dessin, dessiner, générer des photos, Stable Diffusion", "modelo de dibujo, dibujar, generar fotos, Stable Diffusion", "рисование, рисовать, генерация картинок, Stable Diffusion"],
  imageResolution: ["image size, picture size, aspect ratio, landscape, portrait, 16:9", "taille des images, format, paysage, portrait, 16:9", "tamaño de imagen, proporción, horizontal, vertical, 16:9", "размер картинки, соотношение сторон, альбомная, портретная, 16:9"],
  fixedContextSize: ["context length, context size, num_ctx, long chats, how much it remembers, KV cache", "longueur du contexte, taille du contexte, longues discussions", "longitud del contexto, tamaño del contexto, chats largos", "длина контекста, размер контекста, длинные чаты"],
  compactLimitSetting: ["compact, shorten history, auto compact, summarize long chats, when to compact, old messages", "compacter, raccourcir l'historique, résumé automatique, quand compacter, anciens messages", "compactar, acortar el historial, resumen automático, cuándo compactar, mensajes antiguos", "сжатие истории, сократить историю, автосжатие, когда сжимать, старые сообщения"],
  constrainedToolCalls: ["function calling, grammar, JSON, tool format, broken tool calls, constrained tool calls", "appel de fonctions, grammaire, JSON, format des outils, appels d'outils contraints", "llamada a funciones, gramática, JSON, formato de herramientas, llamadas restringidas", "вызов функций, грамматика, JSON, формат инструментов"],

  // Providers
  addProvider: ["API key, OpenAI key, Anthropic key, connect a provider, cloud model, sign in, add account", "clé API, clé OpenAI, clé Anthropic, connecter un fournisseur, modèle cloud, se connecter, ajouter un compte", "clave API, clave de OpenAI, clave de Anthropic, conectar un proveedor, modelo en la nube, iniciar sesión, añadir cuenta", "API-ключ, ключ OpenAI, ключ Anthropic, подключить провайдера, облачная модель, войти, добавить аккаунт"],
  apiKeysGroup: ["saved keys, remove key, password, credentials", "clés enregistrées, supprimer une clé, mot de passe, identifiants", "claves guardadas, quitar una clave, contraseña, credenciales", "сохранённые ключи, удалить ключ, пароль, учётные данные"],
  groupPlans: ["ChatGPT plan, Claude subscription, log in", "abonnement ChatGPT, abonnement Claude, connexion", "plan de ChatGPT, suscripción a Claude, iniciar sesión", "подписка ChatGPT, подписка Claude, вход"],
  onThisComputer: ["Ollama, LM Studio, local servers, vLLM", "Ollama, LM Studio, serveurs locaux", "Ollama, LM Studio, servidores locales", "Ollama, LM Studio, локальные серверы"],

  // Web search
  searchProvider: ["search engine, Google, DuckDuckGo, Bing, Brave, Yahoo, Ecosia, Startpage, Mojeek", "Google, DuckDuckGo, Bing, Brave, Yahoo, Ecosia, Startpage", "buscador, motor de búsqueda, Google, DuckDuckGo, Bing, Brave, Yahoo, Ecosia", "поисковик, поисковая система, Google, DuckDuckGo, Bing, Brave, Yahoo, Яндекс"],
  openAlexKey: ["papers, academic, scholar, science", "articles scientifiques, universitaire", "artículos científicos, académico", "научные статьи, наука"],
  githubToken: ["GitHub search, code search, rate limit", "recherche GitHub, recherche de code", "búsqueda en GitHub, buscar código", "поиск по GitHub, поиск кода"],
  researchRunTitle: ["deep research, reports, sources", "recherche approfondie, rapports, sources", "investigación profunda, informes, fuentes", "глубокое исследование, отчёты, источники"],
  researchModelStart: ["deep research on its own, automatic research, let the model start research, long search", "recherche approfondie automatique, lancer une recherche, recherche longue", "investigación automática, iniciar investigaciones, búsqueda larga", "автоматическое исследование, начинать исследование, долгий поиск"],
  researchMaxDepth: ["deep research, quick, standard, how thorough, highest depth, deep, how many pages, how many minutes", "recherche approfondie, rapide, standard, profondeur, approfondie, combien de pages, combien de minutes", "investigación profunda, rápida, estándar, profundidad, a fondo, cuántas páginas, cuántos minutos", "глубокое исследование, быстрое, стандартное, глубина, сколько страниц, сколько минут"],
  researchKeep: ["delete old research, reports, retention, keep research, research library", "supprimer les anciennes recherches, durée de conservation, conserver les recherches", "borrar investigaciones antiguas, retención, conservar las investigaciones", "удалять старые исследования, срок хранения, хранить исследования"],

  // Statistics
  budgetTitle: ["budget, spending cap, cost limit, too expensive", "budget, plafond de dépenses, limite de coût", "presupuesto, tope de gasto, límite de coste", "бюджет, предел расходов, лимит затрат"],
  budgetEnable: ["turn on budget, stop at the limit, overspending, spend too much, block paid models, enforce limits", "activer le budget, bloquer à la limite, dépassement, dépenser trop, appliquer les limites", "activar el presupuesto, parar en el límite, gastar demasiado, no gastar más, aplicar límites", "включить бюджет, остановить при лимите, не тратить больше, перерасход, соблюдать лимиты"],
  budgetDaily: ["daily budget, daily limit, each day", "budget quotidien, limite journalière", "presupuesto diario, límite diario", "дневной бюджет, лимит в день"],
  budgetMonthly: ["monthly budget, monthly limit, each month", "budget mensuel, limite mensuelle", "presupuesto mensual, límite mensual", "месячный бюджет, лимит в месяц"],
  priceAuto: ["model prices, token price", "prix des modèles, prix des tokens", "precio de los modelos, precio de los tokens", "цены моделей, цена токенов"],
  priceUpdateNow: ["refresh prices, exchange rate", "actualiser les prix, taux de change", "refrescar los precios, tipo de cambio", "обновить цены, курс валют"],
  priceCurrency: ["dollar, euro, USD, EUR, money", "dollar, euro, USD, EUR, monnaie, argent", "dólar, euro, USD, EUR, divisa, dinero", "доллар, евро, рубль, USD, EUR, деньги"],

  // Memory and data
  memoryEnabled: ["remember me, stop remembering, forget", "se souvenir de moi, oublier", "recordarme, olvidar", "помнить меня, забыть"],
  memoryProactive: ["remember automatically, auto save memories, save things about me, learn about me", "mémoriser automatiquement, enregistrer des choses sur moi", "recordar automáticamente, guardar cosas sobre mí", "запоминать автоматически, сохранять обо мне"],
  memoryAboutYou: ["my profile, my name, personal information, facts about me", "mon profil, mon nom, informations personnelles", "mi perfil, mi nombre, información personal", "мой профиль, моё имя, личная информация"],
  storedOnDisk: ["storage used, disk space, how much space", "espace utilisé, espace disque", "espacio usado, espacio en disco", "занятое место, место на диске"],
  eraseData: ["delete, wipe, reset, remove everything", "supprimer, réinitialiser, tout effacer", "eliminar, restablecer, borrar todo", "удалить, сбросить, стереть всё"],
  clearChats: ["delete chats, delete conversations, clear history, erase messages", "supprimer les discussions, supprimer l'historique, effacer les messages", "borrar chats, eliminar conversaciones, borrar historial, borrar mensajes", "удалить чаты, удалить историю, стереть переписку, удалить сообщения"],
  clearSessions: ["delete code history, delete sessions", "supprimer l'historique de code, supprimer les sessions", "borrar el historial de código, eliminar sesiones", "удалить историю кода, удалить сессии"],

  // Diagnostics
  diagVerbose: ["debug mode, detailed logs", "mode débogage, logs détaillés", "modo de depuración, logs detallados", "режим отладки, подробные логи"],
  diagScopes: ["log filter, scopes", "filtre des logs", "filtro de logs", "фильтр логов"],
  diagKeep: ["keep debug logs", "garder les logs de débogage", "conservar los logs de depuración", "сохранять логи отладки"],
  openLogFolder: ["logs, log files, where are the logs", "logs, fichiers journaux, fichiers de log", "logs, archivos de registro", "логи, файлы журналов"],
  diagViewer: ["view logs, console", "voir les logs, console", "ver los logs, consola", "смотреть логи, консоль"],
  diagExport: ["bug report, send logs, support file", "rapport de bug, envoyer les logs, support", "informe de error, enviar los logs, soporte", "отчёт об ошибке, отправить логи, поддержка"],

  // API
  apiServerEnable: ["turn on API, start server, local API, OpenAI endpoint", "activer l'API, démarrer le serveur, API locale", "activar la API, iniciar el servidor, API local", "включить API, запустить сервер, локальный API"],
  apiServerStatus: ["server running, is the API on", "serveur en marche", "servidor en marcha", "сервер работает"],
  apiServerAddress: ["endpoint, localhost, URL, address", "adresse, localhost, point d'accès", "dirección, localhost, punto de acceso", "адрес, localhost, эндпоинт"],
  apiServerPort: ["port number, 11434, network port", "numéro de port", "número de puerto", "номер порта"],
  apiServerKey: ["server key, bearer token, my API key, regenerate key", "clé du serveur, jeton, régénérer la clé", "clave del servidor, token, regenerar la clave", "ключ сервера, токен, перевыпустить ключ"],
  apiMaxParallel: ["concurrent requests, concurrency", "requêtes simultanées", "solicitudes simultáneas", "одновременные запросы"],
  apiQueueWait: ["queue time", "file d'attente", "cola de espera", "время ожидания очереди"],
  apiRequestTimeout: ["time limit, request takes too long", "limite de temps, délai dépassé", "límite de tiempo, tarda demasiado", "ограничение времени, слишком долго"],
  apiMaxBody: ["upload limit, body size, payload", "limite d'envoi, taille du corps", "límite de subida, tamaño del cuerpo", "размер тела запроса, лимит загрузки"],
  apiServerMode: ["agent or model, API with tools", "agent ou modèle, API avec outils", "agente o modelo, API con herramientas", "агент или модель, API с инструментами"],
  apiDefaultModel: ["API model", "modèle de l'API", "modelo de la API", "модель для API"],
  apiListCloud: ["show cloud models in the API", "modèles cloud dans l'API", "mostrar modelos de la nube en la API", "облачные модели в API"],
  apiAgentWebTools: ["API web search", "recherche web de l'API", "búsqueda web de la API", "поиск в сети через API"],
  apiSendReasoning: ["reasoning_content, thinking in the API", "réflexion dans l'API", "pensamiento en la API", "размышления в API"],
  apiAliases: ["rename model, model names, map model", "renommer un modèle, noms de modèles", "renombrar modelo, nombres de modelos", "переименовать модель, имена моделей"],
  apiSystemPrompt: ["API instructions", "instructions de l'API", "instrucciones de la API", "инструкции для API"],
  apiSectionDefaults: ["sampling, generation settings, parameters", "échantillonnage, paramètres de génération", "muestreo, parámetros de generación", "сэмплирование, параметры генерации"],
  apiTemperature: ["creativity, randomness", "créativité, aléatoire", "creatividad, aleatoriedad", "креативность, случайность"],
  apiTopP: ["nucleus sampling", "échantillonnage nucleus", "muestreo nucleus", "сэмплирование nucleus"],
  apiTopK: ["sampling, candidates", "échantillonnage, candidats", "muestreo, candidatos", "сэмплирование, кандидаты"],
  apiMinP: ["sampling, minimum probability", "échantillonnage, probabilité minimale", "muestreo, probabilidad mínima", "сэмплирование, минимальная вероятность"],
  apiRepeatPenalty: ["stop repeating, repetition", "éviter les répétitions", "evitar repeticiones", "повторяется, убрать повторы"],
  apiMaxTokens: ["reply length, max output, longer answers", "longueur des réponses, sortie maximale", "longitud de la respuesta, salida máxima", "длина ответа, максимальный вывод"],
  apiSeed: ["same answer, reproducible, deterministic", "même réponse, reproductible", "misma respuesta, reproducible", "одинаковый ответ, воспроизводимость, зерно"],
  apiOverrideClient: ["force settings, ignore client values", "forcer les réglages, ignorer le client", "forzar los ajustes, ignorar al cliente", "принудительно, игнорировать клиента"],
  apiAllowedOrigins: ["CORS, website access", "CORS, accès des sites", "CORS, acceso de sitios web", "CORS, доступ сайтов"],
  apiOllamaNoKey: ["Ollama compatible, no password", "compatible Ollama, sans mot de passe", "compatible con Ollama, sin contraseña", "совместимость с Ollama, без пароля"],
  apiExtraArgs: ["llama.cpp flags, engine options, command line options, GPU layers, threads", "options de llama.cpp, options du moteur, couches GPU, threads", "opciones de llama.cpp, opciones del motor, capas en GPU, hilos", "флаги llama.cpp, параметры движка, слои на GPU, потоки"],
  apiLogEnable: ["API history, record requests", "historique de l'API, enregistrer les requêtes", "historial de la API, registrar solicitudes", "история API, записывать запросы"],
  apiLogSize: ["log size, log length", "taille du journal", "tamaño del registro", "размер журнала"],

  // Chat and Code preferences
  model: ["default model, switch model, change AI, which model", "modèle par défaut, changer de modèle, changer d'IA", "modelo predeterminado, cambiar de modelo, cambiar la IA", "модель по умолчанию, сменить модель, выбрать модель"],
  effort: ["reasoning, effort, think harder, thinking level, smarter, thinking", "réflexion, raisonnement, effort, niveau de réflexion", "pensamiento, razonamiento, esfuerzo, nivel de razonamiento", "размышление, рассуждение, усилие, уровень рассуждений, думать"],
  allowMaxInChat: ["maximum effort, max thinking", "effort maximal, réflexion maximale", "esfuerzo máximo, máximo razonamiento", "максимальное усилие, максимум размышлений"],
  newChatStart: ["new chat defaults, remember last model, last used, new chats start at", "nouvelle discussion, dernier modèle utilisé, les nouvelles discussions démarrent", "chat nuevo, último modelo usado, los chats nuevos empiezan", "новый чат, последняя модель, новые чаты начинаются с"],
  webAccess: ["internet access, online, offline, go online, search the web, block internet", "accès internet, en ligne, hors ligne, chercher sur le web, bloquer internet", "acceso a internet, en línea, sin conexión, buscar en la web, bloquear internet", "интернет, онлайн, офлайн, искать в сети, запретить интернет"],
  agentBrowser: ["Chrome, set up browser, Chrome for Testing", "Chrome, installer le navigateur", "Chrome, instalar el navegador", "Chrome, установить браузер"],
  browserActions: ["click, scroll, control the browser, fill forms", "cliquer, défiler, contrôler le navigateur, remplir des formulaires", "hacer clic, desplazar, controlar el navegador, rellenar formularios", "клики, прокрутка, управлять браузером, заполнять формы"],
  browserTrustedSites: ["always allowed websites, site permissions, sites that don't ask", "sites toujours autorisés, autorisations des sites, sites sans demander", "sitios siempre permitidos, permisos de sitios, sitios sin preguntar", "всегда разрешённые сайты, разрешения сайтов, сайты без вопросов"],
  customInstructions: ["system prompt, personality, tone, how it should answer, persona, rules", "prompt système, personnalité, ton, comment répondre, règles", "prompt del sistema, personalidad, tono, cómo responder, reglas", "системный промпт, личность, тон, как отвечать, правила"],
  subagentsTitle: ["helpers, parallel agents, multi-agent, delegate", "agents parallèles, multi-agent, déléguer", "agentes en paralelo, multiagente, delegar", "параллельные агенты, несколько агентов, делегировать"],
  subagentsToggle: ["turn off subagents", "désactiver les sous-agents", "desactivar subagentes", "отключить подагентов"],
  subagentConcurrency: ["how many agents at once, concurrency", "combien d'agents à la fois", "cuántos agentes a la vez", "сколько агентов сразу"],
  subagentMaxPerTurn: ["subagent limit, how many subagents, child runs per turn", "limite de sous-agents", "límite de subagentes, subagentes por turno", "лимит подагентов"],
  subagentWorktreesToggle: ["git worktree, separate branch, isolation", "worktree git, branche séparée, isolation", "worktree de git, rama aparte, aislamiento", "git worktree, отдельная ветка, изоляция"],
  subagentModelWeak: ["cheap model, fast model", "modèle économique, modèle rapide", "modelo barato, modelo rápido", "дешёвая модель, быстрая модель"],
  subagentModelMedium: ["balanced model", "modèle équilibré", "modelo equilibrado", "сбалансированная модель"],
  subagentModelStrong: ["best model, smart model", "meilleur modèle, modèle puissant", "mejor modelo, modelo potente", "лучшая модель, мощная модель"],
  skillSuggestionsToggle: ["save as skill, learn from tasks", "enregistrer comme compétence, apprendre des tâches", "guardar como habilidad, aprender de las tareas", "сохранить как навык, учиться на задачах"],
  sandboxTitle: ["virtual machine, VM, container, isolation, safe commands, WSL", "machine virtuelle, VM, conteneur, sandbox, isolation, WSL", "máquina virtual, VM, contenedor, sandbox, aislamiento, WSL", "виртуальная машина, VM, контейнер, sandbox, изоляция, WSL"],
  sandboxBackend: ["Docker, SSH, virtual machine, where commands run, remote machine", "Docker, SSH, machine virtuelle, où les commandes s'exécutent", "Docker, SSH, máquina virtual, dónde se ejecutan los comandos", "Docker, SSH, виртуальная машина, где запускаются команды"],
  sandboxDockerImage: ["container image, Dockerfile", "image du conteneur, Dockerfile", "imagen del contenedor, Dockerfile", "образ контейнера, Dockerfile"],
  sandboxSshHost: ["SSH server, remote machine, remote host", "serveur SSH, machine distante", "servidor SSH, máquina remota", "SSH-сервер, удалённая машина"],
  sandboxTier: ["Python, Node, packages, minimal, standard, full, sandbox size", "Python, Node, paquets, minimal, standard, complet", "Python, Node, paquetes, mínimo, estándar, completo", "Python, Node, пакеты, минимальный, стандартный, полный"],
  sandboxNetwork: ["sandbox internet access, npm install, pip install, offline commands", "accès internet du bac à sable, npm install, pip install", "acceso a internet del entorno aislado, npm install, pip install", "интернет в песочнице, npm install, pip install"],
  lspTitle: ["LSP, code errors, linting, TypeScript, rust-analyzer, IntelliSense", "LSP, erreurs de code, lint, TypeScript", "LSP, errores de código, lint, TypeScript", "LSP, ошибки в коде, линтер, TypeScript"],
  lspWarnings: ["lint warnings, code warnings", "avertissements du code, lint", "avisos del código, lint", "предупреждения в коде, линтер"],
  defaultPermission: ["default permission mode, ask before edits, auto accept, plan only, full access, YOLO mode", "mode d'autorisation par défaut, demander avant de modifier, accepter automatiquement, plan seul, mode YOLO", "modo de permisos predeterminado, preguntar antes de editar, aceptar automáticamente, solo plan, modo YOLO", "режим разрешений по умолчанию, спрашивать перед правками, принимать автоматически, только план, режим YOLO"],

  // Talk
  talkModel: ["model for voice chat", "modèle pour la conversation vocale", "modelo para la conversación por voz", "модель для разговора"],
  voiceLabel: ["change voice, pick a voice, speaker, male voice, female voice, narrator", "changer de voix, choisir une voix, voix masculine, voix féminine", "cambiar la voz, elegir una voz, voz masculina, voz femenina", "сменить голос, выбрать голос, мужской голос, женский голос"],
  voiceEngine: ["text to speech, TTS, natural voice, system voice, cloud voice, read aloud", "synthèse vocale, TTS, voix naturelle, voix du système, lire à voix haute", "texto a voz, TTS, voz natural, voz del sistema, leer en voz alta", "синтез речи, TTS, естественный голос, системный голос, читать вслух"],
  cloudVoiceModel: ["cloud voice, OpenAI voice, ElevenLabs", "voix cloud, voix OpenAI, ElevenLabs", "voz en la nube, voz de OpenAI, ElevenLabs", "облачный голос, голос OpenAI, ElevenLabs"],
  cloudVoiceName: ["cloud voice, speaker", "voix cloud", "voz en la nube", "облачный голос"],
  voicePack: ["download voice, offline voice, speech recognition, transcription", "télécharger la voix, voix hors ligne, reconnaissance vocale, transcription", "descargar la voz, voz sin conexión, reconocimiento de voz, transcripción", "скачать голос, голос офлайн, распознавание речи, расшифровка"],
  voicePreview: ["test voice, listen, sample", "tester la voix, extrait", "probar la voz, muestra", "проверить голос, образец"],
  voiceInputMode: ["microphone, mic, push to talk, hands-free, walkie-talkie, listening, dictation, keyboard, keyboard shortcut, shortcut, hotkey, key to hold", "microphone, micro, appuyer pour parler, mains libres, écoute, dictée, clavier, raccourci clavier, raccourci, touche à maintenir", "micrófono, micro, pulsar para hablar, manos libres, escucha, dictado, teclado, atajo de teclado, atajo, tecla que se mantiene", "микрофон, нажми и говори, без рук, рация, слушать, диктовка, клавиатура, горячая клавиша, сочетание клавиш, удерживать клавишу"],
  voiceSounds: ["breaths, laughs, human sounds", "souffles, rires, sons humains", "respiraciones, risas, sonidos humanos", "вздохи, смех, живые звуки"],
  interfaceSounds: ["sound effects, beeps, mute, chime, turn off sounds", "effets sonores, bips, couper le son, muet", "efectos de sonido, pitidos, silenciar, quitar el sonido", "звуковые эффекты, сигналы, выключить звук, без звука"],
  speed: ["voice speed, talk faster, talk slower, speaking rate", "vitesse de la voix, parler plus vite, parler plus lentement, débit", "velocidad de la voz, hablar más rápido, hablar más lento", "скорость голоса, говорить быстрее, говорить медленнее, темп речи"],

  // Library, extensions, remote access
  enableLibrary: ["search my files, chat with documents, RAG, PDF", "chercher dans mes fichiers, discuter avec mes documents, RAG, PDF", "buscar en mis archivos, chatear con documentos, RAG, PDF", "искать в моих файлах, чат с документами, RAG, PDF"],
  indexedFolders: ["add folder, my files, documents folder, reindex, folders to search", "ajouter un dossier, mes fichiers, réindexer, dossiers où chercher", "añadir carpeta, mis archivos, reindexar, carpetas donde buscar", "добавить папку, мои файлы, переиндексировать, папки для поиска"],
  knowledgeStack: ["vector database, Qdrant, external embeddings", "base de données vectorielle, Qdrant", "base de datos vectorial, Qdrant", "векторная база данных, Qdrant"],
  extensionServers: ["MCP, MCP servers, tools, plugins, connectors", "MCP, serveurs MCP, outils, plugins, connecteurs", "MCP, servidores MCP, herramientas, plugins, conectores", "MCP, MCP-серверы, инструменты, плагины, коннекторы"],
  extensionRemote: ["remote MCP, MCP URL, hosted server", "MCP distant, URL MCP, serveur hébergé", "MCP remoto, URL de MCP, servidor alojado", "удалённый MCP, URL MCP"],
  extensionSkills: ["SKILL.md, slash commands, abilities, add a skill", "SKILL.md, commandes slash, ajouter une compétence", "SKILL.md, comandos con barra, añadir una habilidad", "SKILL.md, слэш-команды, добавить навык"],
  importTab: ["import from Claude Code, Cursor, migrate, move my setup", "importer depuis Claude Code, Cursor, migrer", "importar desde Claude Code, Cursor, migrar", "импорт из Claude Code, Cursor, перенести"],
  toolSearchThreshold: ["too many tools, tool search, fewer tokens", "trop d'outils, moins de tokens", "demasiadas herramientas, menos tokens", "слишком много инструментов, меньше токенов"],
  remoteEnable: ["use from my phone, phone access, control from another device", "utiliser depuis mon téléphone, contrôler depuis un autre appareil", "usar desde mi móvil, controlar desde otro dispositivo", "с телефона, управлять с другого устройства"],
  remotePaired: ["my devices, unpair, revoke, disconnect phone", "mes appareils, dissocier, révoquer", "mis dispositivos, desvincular, revocar", "мои устройства, отвязать, отозвать"],
  remoteCustomRelay: ["relay server, self-hosted, WebSocket", "serveur relais, auto-hébergé", "servidor de retransmisión, autoalojado", "сервер-ретранслятор, свой сервер"],

  // Routines, hooks, projects, permissions
  routinesGroup: ["my scheduled tasks, run now, edit routine, export recipe", "mes tâches planifiées, lancer maintenant", "mis tareas programadas, ejecutar ahora", "мои задачи по расписанию, запустить сейчас"],
  routineAdd: ["new routine, schedule a prompt, create a task", "nouvelle routine, planifier, créer une tâche", "nueva rutina, programar, crear una tarea", "новая рутина, запланировать, создать задачу"],
  routineSchedule: ["frequency, how often, cron, time, when to run, every day, run daily", "fréquence, à quelle heure, cron, quand lancer, tous les jours", "frecuencia, cada cuánto, a qué hora, cron, cuándo ejecutar, cada día", "частота, как часто, во сколько, cron, когда запускать, каждый день"],
  hooksUserGroup: ["my hooks, turn off hook", "mes hooks, désactiver un crochet", "mis hooks, desactivar un gancho", "мои хуки, отключить хук"],
  hooksAddGroup: ["new hook, run a script automatically", "nouveau hook, lancer un script automatiquement", "nuevo hook, ejecutar un script automáticamente", "новый хук, запускать скрипт автоматически"],
  hooksEvent: ["PreToolUse, PostToolUse, trigger", "PreToolUse, PostToolUse, déclencheur", "PreToolUse, PostToolUse, disparador", "PreToolUse, PostToolUse, триггер"],
  hooksMatcher: ["regex, matcher, which tool", "regex, filtre, quel outil", "regex, filtro, qué herramienta", "regex, фильтр, какой инструмент"],
  hooksCommand: ["shell command, script to run", "commande shell, script à lancer", "comando de shell, script que ejecutar", "команда оболочки, какой скрипт запускать"],
  hooksTimeout: ["hook time limit", "limite de temps du crochet", "límite de tiempo del gancho", "ограничение времени хука"],
  hooksProjectGroup: ["trust hooks, repository hooks", "faire confiance aux hooks, hooks du dépôt", "confiar en los hooks, hooks del repositorio", "доверять хукам, хуки репозитория"],
  projectName: ["rename project", "renommer le projet", "renombrar el proyecto", "переименовать проект"],
  projectFolder: ["project path, location, where is the project", "chemin du projet, emplacement", "ruta del proyecto, ubicación", "путь к проекту, расположение"],
  projectDocuments: ["project files, project knowledge", "fichiers du projet, connaissances du projet", "archivos del proyecto, conocimiento del proyecto", "файлы проекта, знания проекта"],
  permissionMode: ["project permission mode, ask first, auto accept edits, plan only, YOLO mode", "mode d'autorisation du projet, demander d'abord, accepter les modifications, mode YOLO", "modo de permisos del proyecto, preguntar antes, aceptar cambios, modo YOLO", "режим разрешений проекта, спрашивать сначала, принимать правки, режим YOLO"],
  removeProject: ["delete project, close project", "supprimer le projet", "eliminar el proyecto, borrar proyecto", "убрать проект, стереть проект"],
  smartApprovals: ["auto approve, stop asking, fewer prompts, risk", "approuver automatiquement, arrêter de demander, moins de questions, risque", "aprobar automáticamente, dejar de preguntar, menos preguntas, riesgo", "одобрять автоматически, перестать спрашивать, меньше вопросов, риск"],
  smartApprovalsRemove: ["delete risk model, free space", "effacer le modèle de risque", "borrar el modelo de riesgo", "стереть модель риска"],
  alwaysAllow: ["allow list, whitelist, run without asking, trusted commands", "liste blanche, exécuter sans demander, commandes autorisées", "lista blanca, ejecutar sin preguntar, comandos permitidos", "белый список, запускать без вопросов, разрешённые команды"],
  neverAllow: ["block list, blacklist, block a command, deny, forbid a command, protect files", "liste noire, bloquer une commande, interdire une commande, refuser, protéger des fichiers", "lista negra, bloquear un comando, prohibir un comando, denegar, proteger archivos", "чёрный список, заблокировать команду, запретить команду, защитить файлы"],
};

/** Names a page or a row's page had before, so the old way of asking still finds it. A page's names count for its rows too. */
export const OLD_PLACES: Record<string, Words> = {
  statistics: ["Statistics", "Statistiques", "Estadísticas", "Статистика"],
  library: ["Library", "Bibliothèque", "Biblioteca", "Библиотека"],
  webPage: ["Web search", "Recherche web", "Búsqueda web", "Поиск в сети"],
  chatMode: ["Preferences", "Préférences", "Preferencias", "Предпочтения"],
  codeMode: ["Preferences", "Préférences", "Preferencias", "Предпочтения"],
  agentBrowser: ["Chat, Preferences", "Chat, Préférences", "Chat, Preferencias", "Чат, Предпочтения"],
  browserActions: ["Chat, Preferences", "Chat, Préférences", "Chat, Preferencias", "Чат, Предпочтения"],
  browserTrustedSites: ["Chat, Preferences", "Chat, Préférences", "Chat, Preferencias", "Чат, Предпочтения"],
  embeddingModel: ["Models, Library", "Modèles, Bibliothèque", "Modelos, Biblioteca", "Модели, Библиотека"],
  defaultPermission: ["Code, Preferences", "Code, Préférences", "Código, Preferencias", "Код, Предпочтения"],
};

/** The words one of the tables above holds for a key, in one language. */
export const wordsFor = (table: Record<string, Words>, key: string, language: string): string[] =>
  (table[key]?.[WORD_LANGUAGES.findIndex((one) => one === language)] ?? "").split(", ").filter(Boolean);
