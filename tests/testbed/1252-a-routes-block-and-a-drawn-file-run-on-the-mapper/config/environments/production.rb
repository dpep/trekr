Rails.application.configure do
  config.cache_classes = true
  config.to_prepare do
    configure
  end
  config.after_initialize do
    configure
  end
  ActiveSupport.on_load(:active_record) do
    configure
  end
end
