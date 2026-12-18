Rails.application.config.to_prepare do
  Post.prepend(Boot)
  Post.class_eval { include Late }
end

Rails.application.config.to_prepare do
  next unless ENV["EXTRA"]

  Post.prepend(Extra)
end
