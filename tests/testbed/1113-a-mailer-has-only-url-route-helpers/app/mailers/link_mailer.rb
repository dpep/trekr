class LinkMailer < ActionMailer::Base
  include Rails.application.routes.url_helpers

  def hi
    home_path
  end
end
