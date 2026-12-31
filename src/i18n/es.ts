export interface TranslationDict {
  app: {
    name: string;
    loading: string;
    loadError: string;
    retry: string;
  };
  languages: {
    es: string;
    en: string;
  };
  errors: {
    generic: string;
    invalidKey: string;
    connection: string;
    rateLimited: string;
    saveFailed: string;
    voiceUnavailable: string;
  };
  onboarding: {
    stepLabel: (current: number, total: number) => string;
    welcomeTitle: string;
    welcomeSubtitle: string;
    chooseLanguageTitle: string;
    chooseLanguageHint: string;
    continueBtn: string;
    backBtn: string;
    apiKeyTitle: string;
    apiKeyDescription: string;
    apiKeyLabel: string;
    apiKeyPlaceholder: string;
    apiKeyEmpty: string;
    apiKeyPrivacyNote: string;
    validateAndContinue: string;
    validating: string;
    voiceTitle: string;
    voiceDescription: string;
    downloadVoiceBtn: string;
    downloadingVoice: string;
    voiceDownloadComplete: string;
    voiceDownloadProgress: (percent: number) => string;
    skipToTextBtn: string;
    readyTitle: string;
    readyDescription: string;
    micTestTitle: string;
    micTestStart: string;
    micTestStop: string;
    micTestHint: string;
    micTestResult: (text: string) => string;
    micTestNoSpeech: string;
    hotkeysTitle: string;
    hotkeyShowHide: string;
    hotkeyEmergencyStop: string;
    finishBtn: string;
    saving: string;
  };
  dock: {
    modeLabel: string;
    modeGuide: string;
    modeAuto: string;
    states: {
      idle: string;
      listening: string;
      capturing: string;
      thinking: string;
      guiding: string;
      awaitingConfirmation: string;
      acting: string;
      verifying: string;
      speaking: string;
      aborted: string;
    };
    micStart: string;
    micStop: string;
    handsFreeOn: string;
    handsFreeOff: string;
    inputPlaceholder: string;
    inputLabel: string;
    sendBtn: string;
    nextStepBtn: string;
    stopBtn: string;
    settingsBtn: string;
    dismissError: string;
    quotaRemaining: (percent: number) => string;
    quotaTooltip: (rolling: number, weekly: number, monthly: number) => string;
    welcomeHint: string;
    youSaidLabel: string;
    confirmation: {
      title: string;
      reasonLabel: string;
      confirmBtn: string;
      cancelBtn: string;
    };
  };
  settings: {
    title: string;
    closeBtn: string;
    languageLabel: string;
    modelLabel: string;
    modelLoading: string;
    modelEmpty: string;
    modelHint: string;
    reasoningLabel: string;
    reasoningModes: {
      auto: string;
      none: string;
      low: string;
      high: string;
    };
    reasoningHint: string;
    mouseSpeedLabel: string;
    mouseSpeeds: {
      slow: string;
      normal: string;
      fast: string;
    };
    hotkeyLabel: string;
    hotkeyHint: string;
    voiceTitle: string;
    voiceReady: string;
    voiceMissing: string;
    voiceWhisper: string;
    voiceSpanish: string;
    voiceEnglish: string;
    voiceDownloadBtn: string;
    voiceDownloading: string;
    bargeInLabel: string;
    echoGuardLabel: string;
    echoGuardStandard: string;
    echoGuardSpeakerSafe: string;
    vadSilenceLabel: string;
    apiKeyTitle: string;
    apiKeyPlaceholder: string;
    apiKeySaveBtn: string;
    apiKeySaving: string;
    apiKeyUpdated: string;
    deepgramTitle: string;
    deepgramHint: string;
    deepgramConfigured: string;
    deepgramNotConfigured: string;
    deepgramPlaceholder: string;
    deepgramSaveBtn: string;
    deepgramClearBtn: string;
    deepgramSaved: string;
    deepgramCleared: string;
    wakeWordTitle: string;
    wakeWordEnableLabel: string;
    wakeWordReady: string;
    wakeWordMissing: string;
    wakeWordDownloadBtn: string;
    wakeWordDownloading: string;
    wakeWordHint: string;
    saveBtn: string;
    saving: string;
    savedNotice: string;
    usageTitle: string;
    usageRolling: string;
    usageWeekly: string;
    usageMonthly: string;
    usageRemaining: (percent: number) => string;
    avatarTitle: string;
    avatarEnabled: string;
    avatarModeLabel: string;
    avatarModes: {
      rig2d: string;
      image: string;
      vrm: string;
    };
    avatarAlwaysOnTop: string;
    avatarAlwaysOnTopHint: string;
    avatarLocked: string;
    avatarSizeLabel: string;
    avatarBounce: string;
    avatarTalkThreshold: string;
    avatarImageSlotsTitle: string;
    avatarSlotIdle: string;
    avatarSlotTalking: string;
    avatarSlotBlink: string;
    avatarSlotThinking: string;
    avatarUploadBtn: string;
    avatarClearBtn: string;
    avatarLoadedTag: string;
    avatarVrmFileLabel: string;
    avatarVrmHint: string;
    avatarVrmSpringBones: string;
    avatarVrmSitMode: string;
    avatarVrmRotationLabel: string;
  };
}

export const es: TranslationDict = {
  app: {
    name: "Tu Asistente",
    loading: "Preparando tu asistente...",
    loadError: "No pudimos cargar tu configuración. Intenta de nuevo en un momento.",
    retry: "Reintentar",
  },
  languages: {
    es: "Español",
    en: "English",
  },
  errors: {
    generic: "Ocurrió un problema inesperado. Por favor, inténtalo de nuevo.",
    invalidKey:
      "La clave de acceso no parece válida. Revísala e inténtalo de nuevo.",
    connection:
      "No pudimos conectarnos en este momento. Comprueba tu conexión a internet e inténtalo de nuevo.",
    rateLimited:
      "Alcanzaste el límite de uso por ahora. Espera un momento antes de volver a intentarlo.",
    saveFailed: "No pudimos guardar tus cambios. Inténtalo de nuevo.",
    voiceUnavailable:
      "El micrófono o el paquete de voz no está disponible en este momento. Puedes seguir escribiendo.",
  },
  onboarding: {
    stepLabel: (current, total) => `Paso ${current} de ${total}`,
    welcomeTitle: "Bienvenido a tu asistente",
    welcomeSubtitle:
      "Te acompaño paso a paso en tu computadora, hablando claro y siempre bajo tu control.",
    chooseLanguageTitle: "Elige tu idioma",
    chooseLanguageHint: "Puedes cambiarlo cuando quieras desde Configuración.",
    continueBtn: "Continuar",
    backBtn: "Atrás",
    apiKeyTitle: "Conecta tu cuenta de OpenCode Go",
    apiKeyDescription:
      "Pega tu clave personal de acceso para que el asistente pueda ver tu pantalla y ayudarte.",
    apiKeyLabel: "Clave de API de OpenCode Go",
    apiKeyPlaceholder: "Pega aquí tu clave",
    apiKeyEmpty: "Por favor, escribe tu clave antes de continuar.",
    apiKeyPrivacyNote:
      "Tu clave se guarda de forma protegida en este equipo de Windows.",
    validateAndContinue: "Validar y continuar",
    validating: "Comprobando...",
    voiceTitle: "Paquete de voz (opcional)",
    voiceDescription:
      "Si descargas la voz, podrás hablar con tu micrófono y escuchar las indicaciones en voz alta.",
    downloadVoiceBtn: "Descargar voz",
    downloadingVoice: "Descargando voz...",
    voiceDownloadComplete: "¡La voz está lista para usar!",
    voiceDownloadProgress: (percent) => `Descargando: ${percent}%`,
    skipToTextBtn: "Continuar en modo texto por ahora",
    readyTitle: "¡Todo listo para empezar!",
    readyDescription:
      "Prueba tu micrófono si quieres y recuerda estos dos atajos útiles.",
    micTestTitle: "Prueba rápida de micrófono",
    micTestStart: "Probar micrófono",
    micTestStop: "Detener prueba",
    micTestHint: "Di algo corto, como «hola», y luego detén la prueba.",
    micTestResult: (text) => `Escuché: «${text}»`,
    micTestNoSpeech:
      "No se escuchó ninguna frase. Puedes seguir usando texto o ajustar el micrófono más tarde.",
    hotkeysTitle: "Atajos rápidos",
    hotkeyShowHide: "Mostrar u ocultar esta barra",
    hotkeyEmergencyStop: "Detener al instante en cualquier momento",
    finishBtn: "Empezar",
    saving: "Guardando...",
  },
  dock: {
    modeLabel: "Modo de ayuda",
    modeGuide: "Guíame",
    modeAuto: "Hazlo por mí",
    states: {
      idle: "Listo",
      listening: "Escuchando...",
      capturing: "Mirando pantalla...",
      thinking: "Pensando...",
      guiding: "Te estoy guiando",
      awaitingConfirmation: "Esperando tu confirmación",
      acting: "Actuando...",
      verifying: "Comprobando...",
      speaking: "Hablando...",
      aborted: "Detenido",
    },
    micStart: "Hablar",
    micStop: "Detener voz",
    handsFreeOn: "Manos libres activo",
    handsFreeOff: "Manos libres",
    inputPlaceholder: "¿En qué te ayudo hoy?",
    inputLabel: "Escribe tu pregunta o pedido",
    sendBtn: "Enviar",
    nextStepBtn: "Ya lo hice / Siguiente",
    stopBtn: "Detener",
    settingsBtn: "Configuración",
    dismissError: "Cerrar aviso",
    quotaRemaining: (percent) => `${percent}% libre`,
    quotaTooltip: (rolling, weekly, monthly) =>
      `Uso disponible — Reciente: ${rolling}% · Semana: ${weekly}% · Mes: ${monthly}%`,
    welcomeHint:
      "Cuéntame qué quieres hacer en tu computadora. En «Guíame» te indico cada paso sin tocar tu ratón.",
    youSaidLabel: "Tú:",
    confirmation: {
      title: "Necesito tu confirmación",
      reasonLabel: "Motivo:",
      confirmBtn: "Confirmar",
      cancelBtn: "Cancelar",
    },
  },
  settings: {
    title: "Configuración",
    closeBtn: "Cerrar",
    languageLabel: "Idioma",
    modelLabel: "Modelo de visión",
    modelLoading: "Cargando modelos...",
    modelEmpty: "No hay modelos disponibles todavía.",
    modelHint: "El modelo elegido analiza la pantalla para guiarte mejor.",
    reasoningLabel: "Nivel de pensamiento",
    reasoningModes: {
      auto: "Automático (rápido)",
      none: "Ninguno",
      low: "Bajo",
      high: "Alto (más preciso)",
    },
    reasoningHint:
      "Si el modelo elegido no admite «Ninguno», se usará «Bajo» automáticamente para responder rápido.",
    mouseSpeedLabel: "Velocidad del ratón",
    mouseSpeeds: {
      slow: "Lenta",
      normal: "Normal",
      fast: "Rápida",
    },
    hotkeyLabel: "Atajo para mostrar u ocultar",
    hotkeyHint: "Ejemplo: Ctrl+Shift+Space. Doble Esc detiene siempre al asistente.",
    voiceTitle: "Voz local",
    voiceReady: "Lista",
    voiceMissing: "Pendiente",
    voiceWhisper: "Reconocimiento de voz",
    voiceSpanish: "Voz en español",
    voiceEnglish: "Voz en inglés",
    voiceDownloadBtn: "Descargar paquete de voz",
    voiceDownloading: "Descargando...",
    bargeInLabel: "Permitir interrumpir hablando (barge-in)",
    echoGuardLabel: "Protección anti-eco",
    echoGuardStandard: "Estándar (auriculares)",
    echoGuardSpeakerSafe: "Seguro para parlantes",
    vadSilenceLabel: "Silencio para fin de turno",
    apiKeyTitle: "Actualizar clave de OpenCode Go",
    apiKeyPlaceholder: "Escribe una nueva clave",
    apiKeySaveBtn: "Guardar clave",
    apiKeySaving: "Validando...",
    apiKeyUpdated: "Tu clave se actualizó correctamente.",
    deepgramTitle: "Deepgram Nova-3 (voz rápida opcional)",
    deepgramHint:
      "Si agregas una clave de Deepgram ($200 gratis en console.deepgram.com), tu voz se transcribe en ~200 ms con fallback automático a Whisper local.",
    deepgramConfigured: "Activa (Nova-3)",
    deepgramNotConfigured: "Sin clave (usando Whisper local)",
    deepgramPlaceholder: "Pega aquí tu clave de Deepgram",
    deepgramSaveBtn: "Guardar",
    deepgramClearBtn: "Quitar",
    deepgramSaved: "Clave de Deepgram guardada.",
    deepgramCleared: "Clave de Deepgram eliminada (usando Whisper local).",
    wakeWordTitle: "Palabra clave local (openWakeWord)",
    wakeWordEnableLabel: "Despertar solo al decir la palabra clave (en Manos libres)",
    wakeWordReady: "Lista",
    wakeWordMissing: "Faltan modelos (3.6 MB)",
    wakeWordDownloadBtn: "Descargar openWakeWord (3.6 MB)",
    wakeWordDownloading: "Descargando modelos...",
    wakeWordHint:
      "Escucha 100% en local ($0 en reposo). Incluye «Hey Jarvis» listo para usar y soporta tu propio «hey_companion.onnx» en la carpeta de modelos.",
    saveBtn: "Guardar cambios",
    saving: "Guardando...",
    savedNotice: "Cambios guardados.",
    usageTitle: "Uso disponible",
    usageRolling: "Reciente",
    usageWeekly: "Semanal",
    usageMonthly: "Mensual",
    usageRemaining: (percent) => `${percent}% libre`,
    avatarTitle: "Avatar de escritorio",
    avatarEnabled: "Mostrar avatar flotante en el escritorio",
    avatarModeLabel: "Tipo de avatar",
    avatarModes: {
      rig2d: "Rig 2D integrado (ultraligero, 0 VRAM)",
      image: "Imagen / PNGTuber (1 o varias JPG/PNG)",
      vrm: "Avatar 3D (.vrm con carga diferida)",
    },
    avatarAlwaysOnTop: "Siempre encima de otras ventanas",
    avatarAlwaysOnTopHint:
      "También puedes decir por voz «no te superpongas» o «oculta el avatar» en cualquier momento.",
    avatarLocked: "Bloquear posición (click-through — Ctrl+Shift+A para alternar)",
    avatarSizeLabel: "Tamaño del avatar",
    avatarBounce: "Rebote suave al hablar",
    avatarTalkThreshold: "Sensibilidad para abrir boca",
    avatarImageSlotsTitle: "Imágenes del avatar (JPG, PNG o WebP)",
    avatarSlotIdle: "Reposo (principal)",
    avatarSlotTalking: "Hablando (opcional)",
    avatarSlotBlink: "Parpadeo (opcional)",
    avatarSlotThinking: "Pensando (opcional)",
    avatarUploadBtn: "Cargar",
    avatarClearBtn: "Quitar",
    avatarLoadedTag: "Cargado",
    avatarVrmFileLabel: "Modelo 3D (.vrm)",
    avatarVrmHint:
      "Se limita a 24 FPS al hablar y libera la VRAM automáticamente al ocultar el avatar.",
    avatarVrmSpringBones: "Física de pelo y ropa (SpringBones, usa más CPU)",
    avatarVrmSitMode: "Mantener sentada (o di «sentate» / «parate»)",
    avatarVrmRotationLabel: "Rotación 3D (o clic derecho + arrastrar)",
  },
};
