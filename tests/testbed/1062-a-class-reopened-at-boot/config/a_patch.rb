Rails.application.config.to_prepare do
  class ::Post
    prepend Boot
  end

  module Admin
    class Panel
      include Boot
    end
  end
end
