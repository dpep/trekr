class SibA < ActionMailer::Base
  include Rails.application.routes.url_helpers

  def a
    home_path
  end
end
