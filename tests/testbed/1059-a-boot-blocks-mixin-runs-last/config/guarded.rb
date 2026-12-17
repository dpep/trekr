Rails.application.config.to_prepare do
  Page.prepend(Always)
  next if ENV["LITE"]

  Page.prepend(Sometimes)
end
