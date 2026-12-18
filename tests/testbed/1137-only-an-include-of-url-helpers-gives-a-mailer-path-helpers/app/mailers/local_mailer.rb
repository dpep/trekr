class LocalMailer < ActionMailer::Base
  def link
    u = Rails.application.routes.url_helpers
    u.home_url
  end

  def b
    home_path
  end
end
