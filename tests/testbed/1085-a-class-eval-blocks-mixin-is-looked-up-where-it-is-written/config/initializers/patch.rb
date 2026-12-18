Rails.application.config.to_prepare do
  Note.class_eval do
    prepend Tracking
  end

  class Post
    prepend Tracking
  end
end
