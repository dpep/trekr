class PagesController < ApplicationController
  def show
    inbox_path
  end

  def next_page
    login_url
  end
end

class LastController < PagesController
  def login_url = "/last"
end
